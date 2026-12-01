//! Wire formats of the netd protocols the supervisor serves (cards W1,
//! W2). Pure functions, unit-tested on the build machine; the sockets are
//! in `netsvc`.

/// Linux address family numbers (the same on every architecture).
pub const AF_INET: i32 = 2;
pub const AF_INET6: i32 = 10;

/// `ResponseCode` values of the netd protocols (system/netd/server).
pub const DNS_QUERY_RESULT: u32 = 222;
pub const DNS_OPERATION_FAILED: u32 = 401;

/// Splits a command line as netd's FrameworkListener does: spaces separate
/// arguments, double quotes group, backslash escapes.
pub fn split_args(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut escaped, mut any) = (false, false, false);
    for ch in line.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            any = true;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            quoted = !quoted;
            any = true;
        } else if ch == ' ' && !quoted {
            if any {
                out.push(std::mem::take(&mut cur));
                any = false;
            }
        } else {
            cur.push(ch);
            any = true;
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// The 4-byte code that starts every answer: three digits and a NUL.
pub fn code(c: u32) -> Vec<u8> {
    format!("{c:03}\0").into_bytes()
}

pub fn be32(v: u32, out: &mut Vec<u8>) {
    out.extend_from_slice(&v.to_be_bytes());
}

pub fn len_and_data(data: &[u8], out: &mut Vec<u8>) {
    be32(data.len() as u32, out);
    out.extend_from_slice(data);
}

/// A failed lookup: code 401, then a 4-byte length and the error.
pub fn failure(err: i32) -> Vec<u8> {
    let mut out = code(DNS_OPERATION_FAILED);
    be32(4, &mut out);
    out.extend_from_slice(&err.to_ne_bytes());
    out
}

/// One resolved address: family, socket type, protocol, raw sockaddr,
/// canonical name.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub flags: i32,
    pub family: i32,
    pub socktype: i32,
    pub protocol: i32,
    pub addr: Vec<u8>,
    pub canonname: Option<Vec<u8>>,
}

/// The answer to a successful `getaddrinfo` (DnsProxyListener::
/// GetAddrInfoHandler): code 222, then per address a 1, the four fields,
/// the address and the canonical name; a 0 ends the list.
pub fn encode_addrinfo(answers: &[Answer]) -> Vec<u8> {
    let mut out = code(DNS_QUERY_RESULT);
    for a in answers {
        be32(1, &mut out);
        be32(a.flags as u32, &mut out);
        be32(a.family as u32, &mut out);
        be32(a.socktype as u32, &mut out);
        be32(a.protocol as u32, &mut out);
        len_and_data(&a.addr, &mut out);
        len_and_data(a.canonname.as_deref().unwrap_or(&[]), &mut out);
    }
    be32(0, &mut out);
    out
}

/// The same answer as Android 5 and older (API 22 and below) read it: per
/// address a raw 64-bit `struct addrinfo` (48 bytes: the four fields and
/// the address length in native order, then padding and pointers, which
/// the reader clears), the address and the canonical name, each after a
/// big-endian length; a 0 ends the list. Android 6.0 changed to
/// [encode_addrinfo]. A 32-bit reader takes the 48 bytes as well: its
/// fields are at the same places, and it reads the length it is sent.
pub fn encode_addrinfo_legacy(answers: &[Answer]) -> Vec<u8> {
    let mut out = code(DNS_QUERY_RESULT);
    for a in answers {
        let mut ai = [0u8; 48];
        for (i, v) in [
            a.flags,
            a.family,
            a.socktype,
            a.protocol,
            a.addr.len() as i32,
        ]
        .into_iter()
        .enumerate()
        {
            ai[i * 4..i * 4 + 4].copy_from_slice(&v.to_ne_bytes());
        }
        len_and_data(&ai, &mut out);
        len_and_data(&a.addr, &mut out);
        len_and_data(a.canonname.as_deref().unwrap_or(&[]), &mut out);
    }
    be32(0, &mut out);
    out
}

/// A `struct hostent` as DnsProxyListener's sendhostent writes it: code
/// 222, the name, aliases (none) ending in an empty entry, address type and
/// length, then each address in a 16-byte slot, ending in an empty entry.
pub fn encode_hostent(name: &[u8], family: i32, addrs: &[&[u8]]) -> Vec<u8> {
    let mut out = code(DNS_QUERY_RESULT);
    let mut n = name.to_vec();
    n.push(0);
    len_and_data(&n, &mut out);
    be32(0, &mut out);
    be32(family as u32, &mut out);
    be32(if family == AF_INET6 { 16 } else { 4 }, &mut out);
    for a in addrs {
        let mut slot = [0u8; 16];
        slot[..a.len().min(16)].copy_from_slice(&a[..a.len().min(16)]);
        len_and_data(&slot, &mut out);
    }
    be32(0, &mut out);
    out
}

/// The guest's interface as `interface getcfg` describes it (network.md:
/// every Nestbox guest has this one).
pub const ETH0_CFG: &str = "52:54:00:12:34:56 10.0.2.15 24 up broadcast running multicast";

/// The answer to one netd command (without the sequence number): a list of
/// (code, text) lines, the last one final.
///
/// `eth0`: the guest's framework finds its network through netd's
/// interface list (Android 4.4's Ethernet tracker, card E4): `lo` and
/// `eth0` are listed and `eth0` has its configuration. Otherwise netd has
/// no interfaces: from Android 5 on NestboxNet registers the network, and
/// the framework's own Ethernet service would run DHCP on a listed eth0.
pub fn netd_answer(args: &[String], eth0: bool) -> Vec<(u32, String)> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let ok = |text: &str| vec![(200, text.to_string())];
    match a.as_slice() {
        // Queries whose callers check the answer's code.
        ["ipfwd", "status", ..] => vec![(211, "Forwarding disabled".into())],
        ["tether", "status", ..] => vec![(210, "Tethering services stopped".into())],
        ["interface", "getcfg", "eth0", ..] if eth0 => vec![(213, ETH0_CFG.into())],
        ["interface", "getcfg", iface, ..] => {
            vec![(213, format!("00:00:00:00:00:00 0.0.0.0 0 down {iface}"))]
        }
        ["interface", "getmtu", ..] => vec![(200, "1500".into())],
        ["clatd", "status", ..] => vec![(223, "Clatd status: stopped".into())],
        ["bandwidth", "getiquota", ..] | ["bandwidth", "getquota", ..] => {
            vec![(220, "0".into())]
        }
        // Lists: no interfaces (or the guest's two), nothing tethered. An
        // empty list is just the final line.
        ["interface", "list", ..] if eth0 => vec![
            (110, "lo".into()),
            (110, "eth0".into()),
            (200, "Interface list completed".into()),
        ],
        ["interface", "list", ..] => ok("Interface list completed"),
        ["tether", "interface", "list", ..] => ok("Tether interface list completed"),
        ["tether", "dns", "list", ..] => ok("Dns forwarder list completed"),
        // Everything else succeeds and changes nothing.
        _ => ok("Command succeeded"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_split_like_netd() {
        assert_eq!(
            split_args(r#"getaddrinfo example.org ^ 1024 0 1 6 100"#),
            [
                "getaddrinfo",
                "example.org",
                "^",
                "1024",
                "0",
                "1",
                "6",
                "100"
            ]
        );
        assert_eq!(
            split_args(r#"5 resolver setnetdns 100 "" 8.8.8.8 "a b""#),
            ["5", "resolver", "setnetdns", "100", "", "8.8.8.8", "a b"]
        );
        assert_eq!(split_args(r"x a\ b"), ["x", "a b"]);
    }

    #[test]
    fn addrinfo_wire_format() {
        let a = Answer {
            flags: 0,
            family: 2,
            socktype: 1,
            protocol: 6,
            addr: vec![2, 0, 0, 80, 93, 184, 216, 34, 0, 0, 0, 0, 0, 0, 0, 0],
            canonname: None,
        };
        let w = encode_addrinfo(&[a]);
        assert_eq!(&w[..4], b"222\0");
        assert_eq!(&w[4..8], &[0, 0, 0, 1]);
        assert_eq!(&w[8..24], &[0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 6]);
        assert_eq!(&w[24..28], &[0, 0, 0, 16]);
        assert_eq!(&w[44..48], &[0, 0, 0, 0]);
        assert_eq!(&w[48..], &[0, 0, 0, 0]);
    }

    #[test]
    fn hostent_wire_format() {
        let w = encode_hostent(b"a.b", 2, &[&[1, 2, 3, 4]]);
        assert_eq!(&w[..4], b"222\0");
        assert_eq!(&w[4..8], &[0, 0, 0, 4]);
        assert_eq!(&w[8..12], b"a.b\0");
        assert_eq!(&w[12..16], &[0, 0, 0, 0]);
        assert_eq!(&w[16..24], &[0, 0, 0, 2, 0, 0, 0, 4]);
        assert_eq!(&w[24..28], &[0, 0, 0, 16]);
        assert_eq!(&w[28..32], &[1, 2, 3, 4]);
        assert_eq!(&w[44..], &[0, 0, 0, 0]);
    }

    #[test]
    fn android_5_reads_raw_addrinfo_structs() {
        let a = Answer {
            flags: 0,
            family: AF_INET6,
            socktype: 1,
            protocol: 6,
            addr: vec![7; 28],
            canonname: Some(b"x ".to_vec()),
        };
        let w = encode_addrinfo_legacy(&[a]);
        assert_eq!(&w[..4], b"222 ");
        assert_eq!(&w[4..8], &48u32.to_be_bytes());
        assert_eq!(&w[12..16], &AF_INET6.to_ne_bytes());
        assert_eq!(&w[24..28], &28i32.to_ne_bytes());
        assert!(w[28..56].iter().all(|&b| b == 0));
        assert_eq!(&w[56..60], &28u32.to_be_bytes());
        assert_eq!(&w[88..92], &2u32.to_be_bytes());
        assert_eq!(&w[92..94], b"x ");
        assert_eq!(&w[94..], &0u32.to_be_bytes());
    }

    #[test]
    fn failures_carry_code_401() {
        let w = failure(7);
        assert_eq!(&w[..8], b"401\0\0\0\0\x04");
        assert_eq!(w.len(), 12);
    }

    #[test]
    fn netd_queries_get_their_codes() {
        let q = |s: &str| netd_answer(&split_args(s), false);
        assert_eq!(q("ipfwd status")[0].0, 211);
        assert_eq!(q("interface getcfg eth0")[0].0, 213);
        assert!(q("interface getcfg eth0")[0].1.contains(" down "));
        assert_eq!(q("network create 100")[0].0, 200);
        assert_eq!(
            q("interface list"),
            [(200, "Interface list completed".to_string())]
        );
        // Android 4.4 (card E4): the guest's interface is listed.
        let e = |s: &str| netd_answer(&split_args(s), true);
        assert_eq!(e("interface list").len(), 3);
        assert_eq!(e("interface list")[1], (110, "eth0".to_string()));
        assert_eq!(e("interface getcfg eth0")[0], (213, ETH0_CFG.to_string()));
        assert!(e("interface getcfg wlan0")[0].1.contains(" down "));
    }
}

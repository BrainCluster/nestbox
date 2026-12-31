//! Route netlink for the guest (network.md section 10): answers the dumps
//! that list network interfaces and addresses (`getifaddrs`, Java's
//! `NetworkInterface` from Android 7, `ip`), which the phone refuses an
//! app, from the fixed table in `nb_abi::netif`. The shim connects a guest
//! `socket(AF_NETLINK, NETLINK_ROUTE)` to the supervisor's `rtnl` socket;
//! each packet the guest sends holds one or more netlink messages, and the
//! answer to each goes back as packets of its own.
//!
//! Other requests are acknowledged (or answered with an empty dump), so a
//! guest `netd` changing routes gets success, as from netd's stub. Routing
//! rules are kept, because Android 13's netd deletes one again and again
//! until there is none left.

use nb_abi::netif::{IFACES, Iface};
use std::sync::Mutex;

const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const RTM_NEWLINK: u16 = 16;
const RTM_GETLINK: u16 = 18;
const RTM_NEWADDR: u16 = 20;
const RTM_GETADDR: u16 = 22;
const RTM_NEWRULE: u16 = 32;
const RTM_DELRULE: u16 = 33;

const NLM_F_REQUEST: u16 = 1;
const NLM_F_MULTI: u16 = 2;
const NLM_F_ACK: u16 = 4;
const NLM_F_DUMP: u16 = 0x300;

const AF_UNSPEC: u8 = 0;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;

const IFLA_ADDRESS: u16 = 1;
const IFLA_BROADCAST: u16 = 2;
const IFLA_IFNAME: u16 = 3;
const IFLA_MTU: u16 = 4;
const IFLA_TXQLEN: u16 = 13;
const IFLA_OPERSTATE: u16 = 16;

const IFA_ADDRESS: u16 = 1;
const IFA_LOCAL: u16 = 2;
const IFA_LABEL: u16 = 3;
const IFA_BROADCAST: u16 = 4;

const RT_SCOPE_UNIVERSE: u8 = 0;
const RT_SCOPE_HOST: u8 = 254;
const IFA_F_PERMANENT: u8 = 0x80;

/// One request's header.
#[derive(Clone, Copy, Debug)]
struct Header {
    ty: u16,
    flags: u16,
    seq: u32,
    pid: u32,
}

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

/// A netlink message under construction: header, then body and attributes.
struct Msg(Vec<u8>);

impl Msg {
    fn new(ty: u16, flags: u16, seq: u32, pid: u32) -> Msg {
        let mut v = vec![0u8; 16];
        v[4..6].copy_from_slice(&ty.to_ne_bytes());
        v[6..8].copy_from_slice(&flags.to_ne_bytes());
        v[8..12].copy_from_slice(&seq.to_ne_bytes());
        v[12..16].copy_from_slice(&pid.to_ne_bytes());
        Msg(v)
    }
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
        while !self.0.len().is_multiple_of(4) {
            self.0.push(0);
        }
    }
    fn attr(&mut self, ty: u16, data: &[u8]) {
        let len = 4 + data.len();
        self.0.extend_from_slice(&(len as u16).to_ne_bytes());
        self.0.extend_from_slice(&ty.to_ne_bytes());
        self.bytes(data);
    }
    fn done(mut self) -> Vec<u8> {
        let len = self.0.len() as u32;
        self.0[0..4].copy_from_slice(&len.to_ne_bytes());
        self.0
    }
}

fn link(i: &Iface, h: Header, flags: u16) -> Vec<u8> {
    let mut m = Msg::new(RTM_NEWLINK, flags, h.seq, h.pid);
    // struct ifinfomsg: family, pad, type, index, flags, change.
    let mut body = vec![AF_UNSPEC, 0];
    body.extend_from_slice(&i.arp_type.to_ne_bytes());
    body.extend_from_slice(&(i.index as i32).to_ne_bytes());
    body.extend_from_slice(&i.flags.to_ne_bytes());
    body.extend_from_slice(&0u32.to_ne_bytes());
    m.bytes(&body);
    let mut name = i.name.to_vec();
    name.push(0);
    m.attr(IFLA_IFNAME, &name);
    m.attr(IFLA_ADDRESS, &i.hwaddr);
    let bcast = if i.arp_type == 1 { [0xff; 6] } else { [0; 6] };
    m.attr(IFLA_BROADCAST, &bcast);
    m.attr(IFLA_MTU, &i.mtu.to_ne_bytes());
    m.attr(IFLA_TXQLEN, &1000u32.to_ne_bytes());
    m.attr(IFLA_OPERSTATE, &[6]); // IF_OPER_UP
    m.done()
}

fn addr4(i: &Iface, h: Header) -> Vec<u8> {
    let mut m = Msg::new(RTM_NEWADDR, NLM_F_MULTI, h.seq, h.pid);
    let scope = if i.arp_type == 1 {
        RT_SCOPE_UNIVERSE
    } else {
        RT_SCOPE_HOST
    };
    // struct ifaddrmsg: family, prefix length, flags, scope, index.
    let mut body = vec![AF_INET, i.prefix, IFA_F_PERMANENT, scope];
    body.extend_from_slice(&i.index.to_ne_bytes());
    m.bytes(&body);
    m.attr(IFA_ADDRESS, &i.ipv4);
    m.attr(IFA_LOCAL, &i.ipv4);
    if i.broadcast != [0; 4] {
        m.attr(IFA_BROADCAST, &i.broadcast);
    }
    let mut label = i.name.to_vec();
    label.push(0);
    m.attr(IFA_LABEL, &label);
    m.done()
}

/// Loopback's IPv6 address; Nestbox gives the guest no other (network.md
/// section 9).
fn addr6_lo(h: Header) -> Vec<u8> {
    let mut m = Msg::new(RTM_NEWADDR, NLM_F_MULTI, h.seq, h.pid);
    let mut body = vec![AF_INET6, 128, IFA_F_PERMANENT, RT_SCOPE_HOST];
    body.extend_from_slice(&1u32.to_ne_bytes());
    m.bytes(&body);
    let mut a = [0u8; 16];
    a[15] = 1;
    m.attr(IFA_ADDRESS, &a);
    m.done()
}

fn done(h: Header) -> Vec<u8> {
    let mut m = Msg::new(NLMSG_DONE, NLM_F_MULTI, h.seq, h.pid);
    m.bytes(&0i32.to_ne_bytes());
    m.done()
}

/// An acknowledgement (error 0) or an error, quoting the request's header.
fn error(h: Header, errno: i32, request: &[u8]) -> Vec<u8> {
    let mut m = Msg::new(NLMSG_ERROR, 0, h.seq, h.pid);
    m.bytes(&(-errno).to_ne_bytes());
    m.bytes(&request[..16]);
    m.done()
}

/// A routing rule: `struct fib_rule_hdr` and the attributes after it.
#[derive(Clone, Debug, PartialEq)]
struct Rule {
    family: u8,
    action: u8,
    attrs: Vec<(u16, Vec<u8>)>,
}

/// The rules the guest added and did not delete.
static RULES: Mutex<Vec<Rule>> = Mutex::new(Vec::new());

fn parse_rule(body: &[u8]) -> Option<Rule> {
    // struct fib_rule_hdr is 12 bytes; the action is the eighth.
    let hdr = body.get(..12)?;
    let mut attrs = Vec::new();
    let mut off = 12;
    while let Some(h) = body.get(off..off + 4) {
        let len = u16::from_ne_bytes([h[0], h[1]]) as usize;
        if len < 4 {
            break;
        }
        let data = body.get(off + 4..off + len)?;
        attrs.push((u16::from_ne_bytes([h[2], h[3]]), data.to_vec()));
        off += align4(len);
    }
    Some(Rule {
        family: hdr[0],
        action: hdr[7],
        attrs,
    })
}

/// Adds a rule or deletes the first one that has everything the request
/// names, as the kernel does; returns the error number. Adding one that is
/// there already is no error: a restarted netd starts over.
fn change_rule(rules: &mut Vec<Rule>, add: bool, body: &[u8]) -> i32 {
    let Some(want) = parse_rule(body) else {
        return 22; // EINVAL
    };
    if add {
        if !rules.contains(&want) {
            rules.push(want);
        }
        return 0;
    }
    let matches = |r: &Rule| {
        r.family == want.family
            && (want.action == 0 || r.action == want.action)
            && want.attrs.iter().all(|a| r.attrs.contains(a))
    };
    match rules.iter().position(matches) {
        Some(i) => {
            rules.remove(i);
            0
        }
        None => 2, // ENOENT
    }
}

/// The answer to one request (its 16-byte header and body), as packets.
fn answer_one(h: Header, msg: &[u8]) -> Vec<Vec<u8>> {
    let body = &msg[16..];
    let family = body.first().copied().unwrap_or(AF_UNSPEC);
    // The kernel takes either bit of NLM_F_DUMP for a dump: WebRTC's and
    // Some getifaddrs send only NLM_F_ROOT, and waited for ever. The low
    // bits of a type say new, delete or get; only for a get do these flags
    // mean a dump.
    let get = h.ty & 3 == 2;
    let dump = get && h.flags & NLM_F_DUMP != 0;
    match h.ty {
        RTM_GETLINK if dump => {
            let mut p: Vec<u8> = Vec::new();
            for i in &IFACES {
                p.extend(link(i, h, NLM_F_MULTI));
            }
            vec![p, done(h)]
        }
        RTM_GETLINK => {
            // ifinfomsg's index, at offset 4.
            let index = body
                .get(4..8)
                .map(|b| i32::from_ne_bytes(b.try_into().unwrap()));
            match IFACES.iter().find(|i| Some(i.index as i32) == index) {
                Some(i) => vec![link(i, h, 0)],
                None => vec![error(h, 19, msg)], // ENODEV
            }
        }
        RTM_GETADDR if dump => {
            let mut p: Vec<u8> = Vec::new();
            if family == AF_UNSPEC || family == AF_INET {
                for i in &IFACES {
                    p.extend(addr4(i, h));
                }
            }
            if family == AF_UNSPEC || family == AF_INET6 {
                p.extend(addr6_lo(h));
            }
            if p.is_empty() {
                vec![done(h)]
            } else {
                vec![p, done(h)]
            }
        }
        // Any other dump: nothing to list.
        _ if dump => vec![done(h)],
        // A single route or address: a get is never left without an answer.
        _ if get => vec![error(h, 95, msg)], // EOPNOTSUPP
        RTM_NEWRULE | RTM_DELRULE => {
            let mut rules = RULES.lock().unwrap_or_else(|e| e.into_inner());
            let e = change_rule(&mut rules, h.ty == RTM_NEWRULE, body);
            if e != 0 || h.flags & NLM_F_ACK != 0 {
                vec![error(h, e, msg)]
            } else {
                Vec::new()
            }
        }
        // Other changes (routes, addresses): done, as netd's stub says.
        _ if h.flags & NLM_F_ACK != 0 => vec![error(h, 0, msg)],
        _ => Vec::new(),
    }
}

/// Everything one guest packet asks: the packets to send back.
pub fn answer(packet: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut off = 0;
    while off + 16 <= packet.len() {
        let rd = |o: usize| u32::from_ne_bytes(packet[off + o..off + o + 4].try_into().unwrap());
        let len = rd(0) as usize;
        if len < 16 || off + len > packet.len() {
            break;
        }
        let h = Header {
            ty: u16::from_ne_bytes(packet[off + 4..off + 6].try_into().unwrap()),
            flags: u16::from_ne_bytes(packet[off + 6..off + 8].try_into().unwrap()),
            seq: rd(8),
            pid: rd(12),
        };
        if h.flags & NLM_F_REQUEST != 0 {
            out.extend(answer_one(h, &packet[off..off + len]));
        }
        off += align4(len);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(ty: u16, flags: u16, seq: u32, family: u8) -> Vec<u8> {
        let mut m = Msg::new(ty, flags, seq, 4242);
        m.bytes(&[family, 0, 0, 0]);
        m.done()
    }

    /// (type, flags, seq, pid, body) of each message in a packet.
    fn parse(p: &[u8]) -> Vec<(u16, u16, u32, u32, Vec<u8>)> {
        let mut v = Vec::new();
        let mut off = 0;
        while off + 16 <= p.len() {
            let len = u32::from_ne_bytes(p[off..off + 4].try_into().unwrap()) as usize;
            v.push((
                u16::from_ne_bytes(p[off + 4..off + 6].try_into().unwrap()),
                u16::from_ne_bytes(p[off + 6..off + 8].try_into().unwrap()),
                u32::from_ne_bytes(p[off + 8..off + 12].try_into().unwrap()),
                u32::from_ne_bytes(p[off + 12..off + 16].try_into().unwrap()),
                p[off + 16..off + len].to_vec(),
            ));
            off += align4(len);
        }
        assert_eq!(off, p.len(), "packet ends with its last message");
        v
    }

    /// The attribute `ty` of a message body after its fixed part.
    fn attr(body: &[u8], fixed: usize, ty: u16) -> Option<Vec<u8>> {
        let mut off = fixed;
        while off + 4 <= body.len() {
            let len = u16::from_ne_bytes(body[off..off + 2].try_into().unwrap()) as usize;
            let t = u16::from_ne_bytes(body[off + 2..off + 4].try_into().unwrap());
            if t == ty {
                return Some(body[off + 4..off + len].to_vec());
            }
            off += align4(len);
        }
        None
    }

    #[test]
    fn link_dump_lists_lo_and_eth0_then_done() {
        let packets = answer(&request(
            RTM_GETLINK,
            NLM_F_REQUEST | NLM_F_DUMP,
            7,
            AF_UNSPEC,
        ));
        assert_eq!(packets.len(), 2);
        let links = parse(&packets[0]);
        assert_eq!(links.len(), 2);
        for (ty, flags, seq, pid, _) in &links {
            assert_eq!(
                (*ty, *flags & NLM_F_MULTI, *seq, *pid),
                (RTM_NEWLINK, NLM_F_MULTI, 7, 4242)
            );
        }
        assert_eq!(attr(&links[1].4, 16, IFLA_IFNAME).unwrap(), b"eth0\0");
        assert_eq!(i32::from_ne_bytes(links[1].4[4..8].try_into().unwrap()), 2);
        assert_eq!(
            attr(&links[1].4, 16, IFLA_ADDRESS).unwrap(),
            [0x52, 0x54, 0, 0x12, 0x34, 0x56]
        );
        assert_eq!(parse(&packets[1])[0].0, NLMSG_DONE);
    }

    #[test]
    fn address_dump_by_family() {
        let all = answer(&request(
            RTM_GETADDR,
            NLM_F_REQUEST | NLM_F_DUMP,
            1,
            AF_UNSPEC,
        ));
        let addrs = parse(&all[0]);
        assert_eq!(addrs.len(), 3); // lo, eth0, lo6
        let eth0 = &addrs[1].4;
        assert_eq!(eth0[..2], [AF_INET, 24]);
        assert_eq!(attr(eth0, 8, IFA_LOCAL).unwrap(), [10, 0, 2, 15]);
        assert_eq!(attr(eth0, 8, IFA_LABEL).unwrap(), b"eth0\0");
        let v4 = answer(&request(
            RTM_GETADDR,
            NLM_F_REQUEST | NLM_F_DUMP,
            1,
            AF_INET,
        ));
        assert_eq!(parse(&v4[0]).len(), 2);
        let v6 = answer(&request(
            RTM_GETADDR,
            NLM_F_REQUEST | NLM_F_DUMP,
            1,
            AF_INET6,
        ));
        assert_eq!(parse(&v6[0]).len(), 1);
    }

    #[test]
    fn one_dump_bit_is_a_dump_and_every_get_is_answered() {
        for flag in [0x100, 0x200] {
            let p = answer(&request(RTM_GETADDR, NLM_F_REQUEST | flag, 1, AF_UNSPEC));
            assert_eq!(parse(&p[0]).len(), 3);
            assert_eq!(parse(&p[1])[0].0, NLMSG_DONE);
        }
        let one = answer(&request(26, NLM_F_REQUEST, 3, AF_INET)); // RTM_GETROUTE
        assert_eq!(parse(&one[0])[0].0, NLMSG_ERROR);
        // RTM_NEWROUTE with NLM_F_REPLACE and NLM_F_EXCL, the same bits.
        let new = answer(&request(24, NLM_F_REQUEST | NLM_F_ACK | 0x300, 3, AF_INET));
        assert_eq!(parse(&new[0])[0].0, NLMSG_ERROR);
    }

    #[test]
    fn changes_are_acknowledged_and_other_dumps_are_empty() {
        let ack = answer(&request(24, NLM_F_REQUEST | NLM_F_ACK, 3, AF_INET)); // RTM_NEWROUTE
        let m = parse(&ack[0]);
        assert_eq!(
            (m[0].0, i32::from_ne_bytes(m[0].4[..4].try_into().unwrap())),
            (NLMSG_ERROR, 0)
        );
        let routes = answer(&request(26, NLM_F_REQUEST | NLM_F_DUMP, 3, AF_INET)); // RTM_GETROUTE
        assert_eq!(routes.len(), 1);
        assert_eq!(parse(&routes[0])[0].0, NLMSG_DONE);
        assert!(answer(&request(24, NLM_F_REQUEST, 3, AF_INET)).is_empty());
    }

    #[test]
    fn a_rule_can_be_deleted_once() {
        let rule = |family: u8, attrs: &[(u16, u32)]| {
            let mut m = Msg(Vec::new());
            m.bytes(&[family, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
            for (t, v) in attrs {
                m.attr(*t, &v.to_ne_bytes());
            }
            m.0
        };
        const PRIORITY: u16 = 6;
        const TABLE: u16 = 15;
        let mut rules = Vec::new();
        let one = rule(AF_INET, &[(PRIORITY, 21000), (TABLE, 1002)]);
        let two = rule(AF_INET, &[(PRIORITY, 21000), (TABLE, 1003)]);
        for r in [&one, &two, &one] {
            assert_eq!(change_rule(&mut rules, true, r), 0);
        }
        assert_eq!(rules.len(), 2);
        let any = |family| rule(family, &[(PRIORITY, 21000)]);
        assert_eq!(change_rule(&mut rules, false, &any(AF_INET6)), 2);
        assert_eq!(change_rule(&mut rules, false, &two), 0);
        assert_eq!(change_rule(&mut rules, false, &two), 2);
        assert_eq!(change_rule(&mut rules, false, &any(AF_INET)), 0);
        assert_eq!(change_rule(&mut rules, false, &any(AF_INET)), 2);
        assert_eq!(change_rule(&mut rules, false, &[0; 4]), 22);
    }

    #[test]
    fn two_requests_in_one_packet_and_a_short_one() {
        let mut p = request(RTM_GETLINK, NLM_F_REQUEST | NLM_F_DUMP, 1, 0);
        p.extend(request(RTM_GETADDR, NLM_F_REQUEST | NLM_F_DUMP, 2, 0));
        assert_eq!(answer(&p).len(), 4);
        assert!(answer(&p[..10]).is_empty());
    }
}

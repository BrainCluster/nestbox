//! The guest's network interfaces as Nestbox shows them (network.md
//! section 10). The phone's sandbox hides the real ones (`/sys/class/net`,
//! `/proc/net/if_inet6`, route netlink dumps and the interface `ioctl`s
//! are all refused), so the guest gets this fixed picture: a loopback and
//! the Ethernet interface NestboxNet announces. Guest traffic goes through
//! the phone's own sockets whatever these say.

/// Name of the supervisor's route netlink socket in the container's `run`
/// directory (`SOCK_SEQPACKET`; one netlink message batch per packet).
pub const RTNL_SOCK: &[u8] = b"rtnl";

pub struct Iface {
    pub name: &'static [u8],
    pub index: u32,
    /// `IFF_*` flags.
    pub flags: u32,
    pub mtu: u32,
    pub hwaddr: [u8; 6],
    /// IPv4 address, prefix length, broadcast address.
    pub ipv4: [u8; 4],
    pub prefix: u8,
    pub broadcast: [u8; 4],
    /// ARPHRD_* hardware type.
    pub arp_type: u16,
}

pub const IFF_UP: u32 = 0x1;
pub const IFF_BROADCAST: u32 = 0x2;
pub const IFF_LOOPBACK: u32 = 0x8;
pub const IFF_RUNNING: u32 = 0x40;
pub const IFF_MULTICAST: u32 = 0x1000;
pub const IFF_LOWER_UP: u32 = 0x10000;

pub const IFACES: [Iface; 2] = [
    Iface {
        name: b"lo",
        index: 1,
        flags: IFF_UP | IFF_LOOPBACK | IFF_RUNNING | IFF_LOWER_UP,
        mtu: 65536,
        hwaddr: [0; 6],
        ipv4: [127, 0, 0, 1],
        prefix: 8,
        broadcast: [0; 4],
        arp_type: 772, // ARPHRD_LOOPBACK
    },
    // The emulator's placeholders, as NestboxNet's network (network.md
    // section 6).
    Iface {
        name: b"eth0",
        index: 2,
        flags: IFF_UP | IFF_BROADCAST | IFF_RUNNING | IFF_MULTICAST | IFF_LOWER_UP,
        mtu: 1500,
        hwaddr: [0x52, 0x54, 0x00, 0x12, 0x34, 0x56],
        ipv4: [10, 0, 2, 15],
        prefix: 24,
        broadcast: [10, 0, 2, 255],
        arp_type: 1, // ARPHRD_ETHER
    },
];

/// The interface called `name` (without its NUL), if any.
pub fn by_name(name: &[u8]) -> Option<&'static Iface> {
    IFACES.iter().find(|i| i.name == name)
}

/// The IPv4 netmask of a prefix length.
pub fn netmask(prefix: u8) -> [u8; 4] {
    let m: u32 = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix as u32)
    };
    m.to_be_bytes()
}

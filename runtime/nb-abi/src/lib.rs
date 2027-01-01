//! Constants and wire structures shared by the loader, shim and supervisor.
//! Must stay `no_std` and dependency-free.
//!
//! Specs: docs/specs/address-space.md (SP1), metadb.md (SP4).
#![no_std]

pub mod bipc;
pub mod devipc;
pub mod netif;
pub mod nr_arm;
pub mod nr_arm64;

/// Syscall numbers of the architecture this crate is compiled for. On
/// non-ARM hosts (unit tests) this is the arm64 table.
#[cfg(target_arch = "arm")]
pub use nr_arm as nr;
#[cfg(not(target_arch = "arm"))]
pub use nr_arm64 as nr;

pub const AUDIT_ARCH_AARCH64: u32 = 0xC000_00B7;
pub const AUDIT_ARCH_ARM: u32 = 0x4000_0028;

// ---------------------------------------------------------------------------
// Zone layout (SP1 sections 1 and 2)
// ---------------------------------------------------------------------------

pub const ZONE_BASE_ARM64: u64 = 0x20_0000_0000;
pub const ZONE_BASE_ARM: u64 = 0xBF00_0000;
pub const ZONE_SIZE: u64 = 0x100_0000;
/// `nb-a32`, the 64-bit program that runs 32-bit guests on phones without
/// AArch32 (arm32-translation.md section 3.7): its link base and zone.
/// The 64-bit side of the filter never traps syscalls made from it.
pub const ZONE_BASE_A32: u64 = 0x30_0000_0000;
pub const ZONE_SIZE_A32: u64 = 0x400_0000;
/// Where `nb-a32` keeps a translated process's 4 GiB of guest memory: guest
/// address `a` is host address `A32_ARENA + a` in that process (spec
/// section 3.3). The broker reads translated processes' memory there.
pub const A32_ARENA: u64 = 0x40_0000_0000;

#[cfg(target_arch = "arm")]
pub const ZONE_BASE: usize = ZONE_BASE_ARM as usize;
#[cfg(not(target_arch = "arm"))]
pub const ZONE_BASE: usize = ZONE_BASE_ARM64 as usize;

pub const ENTRY_TABLE_OFFSET: usize = 0x40_0000;
pub const ENTRY_TABLE_SIZE: usize = 0x1_0000;
pub const STATE_OFFSET: usize = 0x80_0000;
pub const STATE_AREA_SIZE: usize = 0x10_0000;

/// Value the loader stores in the guest's `AT_FLAGS` auxv entry so patched
/// guest libraries can detect the entry table.
pub const AT_FLAGS_NESTBOX: usize = 0x6E62;

/// The entry table at `ZONE_BASE + ENTRY_TABLE_OFFSET` (address-space.md
/// section 6), read-only. Patched guest libraries (card R4) call `syscall`
/// instead of trapping. The same layout on both ABIs up to `syscall`, whose
/// width is the process's.
#[repr(C)]
pub struct EntryTable {
    pub magic: u32,
    pub version: u32,
    /// Entries after the header; 1: `syscall`.
    pub count: u32,
    pub _pad: u32,
    /// `extern "C" fn(nr: usize, args: *const [usize; 6]) -> isize`,
    /// -errno on failure. Enters the same dispatcher as a trap.
    pub syscall: usize,
}
pub const ENTRY_MAGIC: u32 = 0x4E42_4554; // "NBET"
pub const ENTRY_VERSION: u32 = 1;

/// Syscall statistics of the whole container (card R4): `<sock_dir>/stats`,
/// shared by every guest process at `ZONE_BASE + STATS_OFFSET`, zeroed at
/// each boot. Counters are added to atomically; `nb.py guest stats` reads
/// them.
#[repr(C)]
pub struct Stats {
    pub magic: u32,
    pub version: u32,
    pub _pad: [u32; 2],
    /// Syscalls that reached the shim through a trap, by ABI (0 arm64,
    /// 1 arm32) and number.
    pub traps: [[u64; STATS_NR]; 2],
    /// Syscalls that reached it through the entry table.
    pub fast: [[u64; STATS_NR]; 2],
}
pub const STATS_NR: usize = 512;
pub const STATS_MAGIC: u32 = 0x4E42_5354; // "NBST"
pub const STATS_VERSION: u32 = 1;
pub const STATS_OFFSET: usize = 0x90_0000;
pub const STATS_SIZE: usize = (core::mem::size_of::<Stats>() + 4095) & !4095;
pub const STATS_FILE: &str = "stats";
const _: () = assert!(STATS_OFFSET + STATS_SIZE <= ZONE_SIZE as usize);

// ---------------------------------------------------------------------------
// errno values (identical on arm and arm64)
// ---------------------------------------------------------------------------

pub mod errno {
    pub const EPERM: i32 = 1;
    pub const ENOENT: i32 = 2;
    pub const ESRCH: i32 = 3;
    pub const EINTR: i32 = 4;
    pub const EIO: i32 = 5;
    pub const ENXIO: i32 = 6;
    pub const ENOEXEC: i32 = 8;
    pub const EBADF: i32 = 9;
    pub const EAGAIN: i32 = 11;
    pub const ENOMEM: i32 = 12;
    pub const EACCES: i32 = 13;
    pub const EPROTONOSUPPORT: i32 = 93;
    pub const EADDRNOTAVAIL: i32 = 99;
    pub const ECONNRESET: i32 = 104;
    pub const EFAULT: i32 = 14;
    pub const EBUSY: i32 = 16;
    pub const EEXIST: i32 = 17;
    pub const ENODEV: i32 = 19;
    pub const ENOTDIR: i32 = 20;
    pub const EISDIR: i32 = 21;
    pub const EINVAL: i32 = 22;
    pub const ENOTTY: i32 = 25;
    pub const ERANGE: i32 = 34;
    pub const ENAMETOOLONG: i32 = 36;
    pub const ENOSYS: i32 = 38;
    pub const ELOOP: i32 = 40;
    pub const ENODATA: i32 = 61;
    pub const ECONNREFUSED: i32 = 111;
}

// ---------------------------------------------------------------------------
// Process state (SP1 section 4)
// ---------------------------------------------------------------------------

pub const STATE_MAGIC: u32 = 0x4E42_5354; // "NBST"
/// 2: `display` (card K8). 4: `a32` and `translate32` (card Y1).
pub const STATE_VERSION: u32 = 4;
pub const MAX_BINDINGS: usize = 64;
pub const MAX_GROUPS: usize = 64;

/// Longest guest or host path the shim handles, excluding the NUL.
pub const PATH_MAX: usize = 4095;

/// Length-prefixed byte string with inline storage. Not NUL-terminated.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PathBuf<const N: usize> {
    pub len: u16,
    pub bytes: [u8; N],
}

impl<const N: usize> PathBuf<N> {
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..(self.len as usize).min(N)]
    }

    /// Stores `s`; returns false (leaving the buffer unchanged) if it does not fit.
    pub fn set(&mut self, s: &[u8]) -> bool {
        if s.len() > N {
            return false;
        }
        self.bytes[..s.len()].copy_from_slice(s);
        self.len = s.len() as u16;
        true
    }
}

pub type ShortPath = PathBuf<254>;
pub type LongPath = PathBuf<4094>;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Binding {
    pub guest: ShortPath,
    pub host: ShortPath,
    pub flags: u32,
}

pub const BINDING_READ_ONLY: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Creds {
    pub ruid: u32,
    pub euid: u32,
    pub suid: u32,
    pub fsuid: u32,
    pub rgid: u32,
    pub egid: u32,
    pub sgid: u32,
    pub fsgid: u32,
    pub ngroups: u32,
    pub groups: [u32; MAX_GROUPS],
    pub securebits: u32,
    pub cap_effective: u64,
    pub cap_permitted: u64,
    pub cap_inheritable: u64,
    pub cap_bounding: u64,
}

/// Guest-visible state of SIGSYS (SP2 section 10).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SigState {
    pub handler: u64,
    pub flags: u64,
    pub restorer: u64,
    pub mask: u64,
    pub blocked: u32,
    pub _pad: u32,
}

/// `ProcState.profile` bits (card E0, container-layout.md section 2.1;
/// `nb_supervisor::profile` maps the manifest's names to them).
pub const PROFILE_GOLDFISH: u32 = 1 << 0;
pub const PROFILE_LEGACY_ALARM: u32 = 1 << 1;
pub const PROFILE_LEGACY_LOGGER: u32 = 1 << 2;
pub const PROFILE_HWBINDER: u32 = 1 << 3;
pub const PROFILE_ANON_COPY: u32 = 1 << 4;
pub const PROFILE_TRACE: u32 = 1 << 5;
/// Android 5 and older: the supervisor answers vold's clients
/// (`/dev/socket/vold`) with a mounted SD card (container-layout.md
/// section 2.5). Set from the ROM's Android version, not by name.
pub const PROFILE_VOLD_STUB: u32 = 1 << 6;
/// Android 4.4 and older: binder protocol 7, its 32-bit structures (card
/// E4, binder-wire.md addendum E4). Set from the ROM's Android version.
pub const PROFILE_BINDER7: u32 = 1 << 7;
/// A ROM built for one CPU (`ANDROID_SMP=0`, like Google's Android 4.4
/// emulator images): its code has no memory barriers, so every guest
/// process runs on one core (card E4). `nb-run` pins the first process.
pub const PROFILE_UNIPROCESSOR: u32 = 1 << 8;
/// Android 4.4 and older: a 32-bit guest program gets the kernel's legacy,
/// bottom-up memory layout (mappings from 0x40000000 up), as the phones of
/// its time had, not the top-down one a 64-bit kernel gives 32-bit
/// processes (mappings below 0xff000000). Old code takes addresses for
/// signed numbers: Unity 3's embedded linker refuses any library mapped at
/// 0x80000000 or above (Temple Run). The exec that starts the loader raises
/// the soft stack limit to unlimited, which selects that layout; the loader
/// sets it back ([`LEGACY_STACK_LIMIT`]). Set from the ROM's Android
/// version.
pub const PROFILE_LEGACY_MMAP: u32 = 1 << 9;
/// Android 14 and later: apexd mounts the APEX modules itself, through loop
/// devices the shim stands in for (`nb_shim::loopdev`, card E11). Set from
/// the ROM's Android version.
pub const PROFILE_APEXD: u32 = 1 << 10;
/// The soft stack limit the loader restores after a legacy-layout exec:
/// Android's.
pub const LEGACY_STACK_LIMIT: u64 = 8 << 20;
/// `RLIMIT_STACK`.
pub const RLIMIT_STACK: u32 = 3;

pub const COUNTER_TRAPS: usize = 0;
pub const COUNTER_UNHANDLED: usize = 1;

/// One per guest process, at `ZONE_BASE + STATE_OFFSET`. Uses only
/// fixed-width fields so the layout is identical for arm and arm64 and can be
/// handed from a 64-bit process to a 32-bit loader unchanged.
#[repr(C)]
pub struct ProcState {
    pub magic: u32,
    pub version: u32,
    pub used_len: u32,
    pub filter_installed: u32,
    // Container configuration, written once by the supervisor.
    pub root: ShortPath,
    pub links: ShortPath,
    pub loader64: ShortPath,
    pub loader32: ShortPath,
    /// Host path of `nb-a32` (card Y1); empty where it is not packaged.
    pub a32: ShortPath,
    pub sock_dir: ShortPath,
    pub init_pid: i32,
    pub profile: u32,
    /// 1: 32-bit guest programs run under `nb-a32` (the phone has no
    /// AArch32, or the virtual phone's setting forces it; card Y7).
    pub translate32: u32,
    /// The Android process group (`uid_*/pid_<this>`) the process put itself
    /// or a forebear in; 0: none. Per process, kept across fork and exec.
    pub cgroup: i32,
    /// The guest's screen (card K8); all zero in a state from before it,
    /// which `Display::or_default` reads as the old fixed mode.
    pub display: devipc::Display,
    /// The `uname` release the guest is shown, NUL-terminated; empty for
    /// the host's (card E9, nb_supervisor::vintf).
    pub kernel_release: [u8; 64],
    pub n_bindings: u32,
    pub bindings: [Binding; MAX_BINDINGS],
    // Per-process, mutable.
    pub creds: Creds,
    pub umask: u32,
    pub sig: SigState,
    pub cwd: LongPath,
    pub exe: LongPath,
    pub counters: [u64; 16],
}

const _: () = assert!(core::mem::size_of::<ProcState>() <= STATE_AREA_SIZE);
const _: () = assert!(core::mem::size_of::<ProcState>().is_multiple_of(8));
const _: () = assert!(core::mem::size_of::<ShortPath>() == 256);
const _: () = assert!(core::mem::size_of::<LongPath>() == 4096);
const _: () = assert!(core::mem::size_of::<Creds>() == 36 + 4 * MAX_GROUPS + 4 + 32);

// ---------------------------------------------------------------------------
// File metadata xattr (SP4)
// ---------------------------------------------------------------------------

pub const META_XATTR: &core::ffi::CStr = c"user.nb";
pub const META_LEN: usize = 20;
pub const META_VERSION: u8 = 1;

pub const META_KIND_REAL: u8 = 0;
pub const META_KIND_CHR: u8 = 1;
pub const META_KIND_BLK: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Meta {
    pub kind: u8,
    /// Permission bits including setuid, setgid and sticky (07777).
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    pub rdev: u32,
    /// 0 = report the real link count.
    pub nlink: u32,
}

pub fn meta_encode(m: &Meta) -> [u8; META_LEN] {
    let mut b = [0u8; META_LEN];
    b[0] = META_VERSION;
    b[1] = m.kind;
    b[2..4].copy_from_slice(&(m.mode & 0o7777).to_le_bytes());
    b[4..8].copy_from_slice(&m.uid.to_le_bytes());
    b[8..12].copy_from_slice(&m.gid.to_le_bytes());
    b[12..16].copy_from_slice(&m.rdev.to_le_bytes());
    b[16..20].copy_from_slice(&m.nlink.to_le_bytes());
    b
}

/// `None` for a wrong length or version (treated as "attribute absent").
pub fn meta_decode(b: &[u8]) -> Option<Meta> {
    if b.len() != META_LEN || b[0] != META_VERSION {
        return None;
    }
    let u32at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    Some(Meta {
        kind: b[1],
        mode: u16::from_le_bytes([b[2], b[3]]) & 0o7777,
        uid: u32at(4),
        gid: u32at(8),
        rdev: u32at(12),
        nlink: u32at(16),
    })
}

/// The credentials after `execve` of a file with guest `mode`, owned by
/// `uid`:`gid` (syscalls.md section 5): Linux's set-user-ID and
/// set-group-ID rule. The effective ids become the file's, and the saved
/// and file-system ids follow the effective ones. A process that becomes
/// root this way gets root's capabilities (the inheritable set and the
/// bounding set, all effective), as on Linux without file capabilities.
/// Without either bit nothing changes.
pub fn exec_creds(c: &Creds, mode: u16, uid: u32, gid: u32) -> Creds {
    const S_ISUID: u16 = 0o4000;
    const S_ISGID: u16 = 0o2000;
    let mut n = *c;
    if mode & (S_ISUID | S_ISGID) == 0 {
        return n;
    }
    if mode & S_ISUID != 0 {
        n.euid = uid;
    }
    // Set-group-ID without group execute marks mandatory locking, not an
    // identity change.
    if mode & S_ISGID != 0 && mode & 0o010 != 0 {
        n.egid = gid;
    }
    n.suid = n.euid;
    n.fsuid = n.euid;
    n.sgid = n.egid;
    n.fsgid = n.egid;
    if n.euid == 0 && c.euid != 0 {
        n.cap_permitted = c.cap_inheritable | c.cap_bounding;
        n.cap_effective = n.cap_permitted;
    }
    n
}

/// Whether the guest process `c` may write a file with the owner and mode
/// `m`. A file without any recorded is root's, as `stat` reports it.
pub fn may_write(c: &Creds, m: Option<&Meta>) -> bool {
    let Some(m) = m else {
        return c.ruid == 0;
    };
    let groups = &c.groups[..(c.ngroups as usize).min(MAX_GROUPS)];
    let bit = if c.ruid == 0 {
        return true;
    } else if c.ruid == m.uid {
        0o200
    } else if c.rgid == m.gid || groups.contains(&m.gid) {
        0o020
    } else {
        0o002
    };
    m.mode & bit != 0
}

/// Mode bits the real file gets so the app can always use it (SP4 section 3).
pub fn real_mode(guest_mode: u16, is_dir: bool) -> u16 {
    (guest_mode & 0o777) | if is_dir { 0o700 } else { 0o600 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_write() {
        // SAFETY: plain numbers, for which all zero is valid.
        let root: Creds = unsafe { core::mem::zeroed() };
        let mut app = root;
        (app.ruid, app.rgid, app.ngroups) = (10050, 10050, 1);
        app.groups[0] = 3003;
        let file = |uid, gid, mode| Meta {
            uid,
            gid,
            mode,
            ..Meta::default()
        };
        assert!(!may_write(&app, None));
        assert!(!may_write(&app, Some(&file(1000, 1000, 0o644))));
        assert!(may_write(&app, Some(&file(10050, 10050, 0o600))));
        assert!(!may_write(&app, Some(&file(10050, 10050, 0o444))));
        assert!(may_write(&app, Some(&file(0, 3003, 0o660))));
        assert!(!may_write(&app, Some(&file(0, 3004, 0o660))));
        assert!(may_write(&root, None));
    }

    #[test]
    fn exec_set_user_id() {
        let app = Creds {
            ruid: 10050,
            euid: 10050,
            suid: 10050,
            fsuid: 10050,
            rgid: 10050,
            egid: 10050,
            sgid: 10050,
            fsgid: 10050,
            ngroups: 0,
            groups: [0; MAX_GROUPS],
            securebits: 0,
            cap_effective: 0,
            cap_permitted: 0,
            cap_inheritable: 0,
            cap_bounding: 0x3f_ffff_ffff,
        };
        // No bit: unchanged.
        assert_eq!(exec_creds(&app, 0o755, 0, 0), app);
        // Set-user-ID root: effective root with root's capabilities, the
        // real id kept.
        let r = exec_creds(&app, 0o6755, 0, 2000);
        assert_eq!((r.ruid, r.euid, r.suid, r.fsuid), (10050, 0, 0, 0));
        assert_eq!((r.rgid, r.egid, r.sgid), (10050, 2000, 2000));
        assert_eq!(
            (r.cap_permitted, r.cap_effective),
            (0x3f_ffff_ffff, 0x3f_ffff_ffff)
        );
        // Set-user-ID to another user: no capabilities.
        let o = exec_creds(&app, 0o4755, 1000, 1000);
        assert_eq!((o.euid, o.egid, o.cap_effective), (1000, 10050, 0));
        // Set-group-ID without group execute: no change of group.
        assert_eq!(exec_creds(&app, 0o2745, 0, 2000).egid, 10050);
    }

    #[test]
    fn meta_round_trip() {
        let m = Meta {
            kind: META_KIND_CHR,
            mode: 0o4755,
            uid: 1000,
            gid: 2000,
            rdev: 0x103,
            nlink: 2,
        };
        assert_eq!(meta_decode(&meta_encode(&m)), Some(m));
    }

    #[test]
    fn meta_rejects_bad_input() {
        let mut b = meta_encode(&Meta::default());
        assert_eq!(meta_decode(&b[..19]), None);
        b[0] = 2;
        assert_eq!(meta_decode(&b), None);
        assert_eq!(meta_decode(&[]), None);
    }

    #[test]
    fn meta_masks_mode() {
        let m = Meta {
            mode: 0o170644,
            ..Meta::default()
        };
        assert_eq!(meta_decode(&meta_encode(&m)).unwrap().mode, 0o0644);
    }

    #[test]
    fn real_modes() {
        assert_eq!(real_mode(0o000, false), 0o600);
        assert_eq!(real_mode(0o750, false), 0o750);
        assert_eq!(real_mode(0o4755, false), 0o755);
        assert_eq!(real_mode(0o000, true), 0o700);
        assert_eq!(real_mode(0o055, true), 0o755);
    }

    #[test]
    fn pathbuf_set() {
        let mut p = ShortPath {
            len: 0,
            bytes: [0; 254],
        };
        assert!(p.set(b"/system"));
        assert_eq!(p.as_bytes(), b"/system");
        assert!(!p.set(&[b'a'; 255]));
        assert_eq!(p.as_bytes(), b"/system");
    }
}

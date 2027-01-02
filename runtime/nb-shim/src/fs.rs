//! Path-taking syscalls and file metadata. Specs: paths.md (SP3), metadb.md
//! (SP4), syscalls.md section 3.

use crate::path;
use crate::sys;
use crate::sys::*;
use core::sync::atomic::{AtomicBool, Ordering};
use nb_abi::errno::*;
use nb_abi::{META_KIND_BLK, META_KIND_CHR, META_LEN, META_XATTR, Meta, PATH_MAX, nr};

pub type R = Result<isize, isize>;

/// Collapses a `Result` whose both arms are raw syscall return values.
pub fn flat(r: R) -> isize {
    match r {
        Ok(v) | Err(v) => v,
    }
}

fn err(e: i32) -> isize {
    -(e as isize)
}

const HP_CAP: usize = PATH_MAX + 256 + 8;

/// A NUL-terminated host path.
pub struct HostPath {
    buf: [u8; HP_CAP],
    len: usize,
}

impl HostPath {
    pub const fn new() -> Self {
        Self {
            buf: [0; HP_CAP],
            len: 0,
        }
    }
    pub fn ptr(&self) -> *const u8 {
        self.buf.as_ptr()
    }
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// A normalised guest path.
pub struct GuestPath {
    pub buf: [u8; PATH_MAX + 1],
    pub len: usize,
}

impl GuestPath {
    pub const fn new() -> Self {
        Self {
            buf: [0; PATH_MAX + 1],
            len: 0,
        }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// Borrows the guest's NUL-terminated string at `p`.
///
/// # Safety
/// `p` must be NULL or point into readable guest memory.
unsafe fn guest_str<'a>(p: *const u8) -> Result<&'a [u8], isize> {
    if p.is_null() {
        return Err(err(EFAULT));
    }
    // SAFETY: bounded scan of pages found readable (card H4).
    match unsafe { guest_strnlen(p, PATH_MAX + 1) } {
        // SAFETY: n bytes were just read.
        Ok(n) => Ok(unsafe { core::slice::from_raw_parts(p, n) }),
        Err(StrErr::Fault) => Err(err(EFAULT)),
        Err(StrErr::TooLong) => Err(err(ENAMETOOLONG)),
    }
}

/// Guest-namespace path of an open directory fd, or of the working directory
/// for `AT_FDCWD`.
fn fd_guest_path(fd: i32, out: &mut [u8]) -> Result<usize, isize> {
    let mut link = [0u8; 40];
    let name: &[u8] = if fd == AT_FDCWD {
        b"/proc/self/cwd\0"
    } else {
        if fd < 0 {
            return Err(err(EBADF));
        }
        let mut d = [0u8; 20];
        let digits = fmt_dec(fd as u64, &mut d);
        let p = b"/proc/self/fd/";
        link[..p.len()].copy_from_slice(p);
        link[p.len()..p.len() + digits.len()].copy_from_slice(digits);
        &link[..p.len() + digits.len() + 1]
    };
    let mut host = [0u8; PATH_MAX + 1];
    // SAFETY: valid NUL-terminated path and output buffer.
    let n = unsafe {
        sys!(
            nr::READLINKAT,
            AT_FDCWD,
            name.as_ptr(),
            host.as_mut_ptr(),
            host.len()
        )
    };
    if n < 0 {
        return Err(err(EBADF));
    }
    if host[0] != b'/' {
        return Err(err(ENOTDIR));
    }
    path::to_guest(st(), &host[..n as usize], out).map_err(err)
}

/// Translates a guest path argument to a host path (SP3 section 1).
///
/// # Safety
/// `p` must be NULL or point into readable guest memory.
pub unsafe fn xlate(
    dirfd: i32,
    p: *const u8,
    hp: &mut HostPath,
    g: &mut GuestPath,
) -> Result<(), isize> {
    // SAFETY: forwarded.
    let s = unsafe { guest_str(p)? };
    if s.is_empty() {
        return Err(err(ENOENT));
    }
    let norm = if s[0] == b'/' {
        path::normalize(s, &mut g.buf).map_err(err)?
    } else {
        let mut joined = [0u8; 2 * PATH_MAX + 2];
        let base = fd_guest_path(dirfd, &mut joined[..PATH_MAX])?;
        if base + 1 + s.len() > joined.len() {
            return Err(err(ENAMETOOLONG));
        }
        joined[base] = b'/';
        joined[base + 1..base + 1 + s.len()].copy_from_slice(s);
        path::normalize(&joined[..base + 1 + s.len()], &mut g.buf).map_err(err)?
    };
    g.len = norm.len;
    map_pid1(g);
    let mut n = path::to_host(st(), &g.buf[..g.len], &mut hp.buf[..HP_CAP - 2]).map_err(err)?;
    if norm.must_be_dir {
        hp.buf[n] = b'/';
        n += 1;
    }
    hp.buf[n] = 0;
    hp.len = n;
    if path::on_card(g.bytes()) {
        card_names(hp, g.len);
    }
    Ok(())
}

/// A phone's SD card takes no notice of upper and lower case in names; the
/// container's is a directory of the app, where the kernel does. A path on
/// the card that does not exist as it is written gets the names that do
/// (paths.md section 5a). `guest_len` limits the work to the guest's part.
#[inline(never)]
fn card_names(hp: &mut HostPath, guest_len: usize) {
    // SAFETY: valid NUL-terminated path.
    let there = |p: &[u8]| unsafe { sys!(nr::FACCESSAT, AT_FDCWD, p.as_ptr(), 0) } != err(ENOENT);
    if there(&hp.buf) {
        return;
    }
    // The first name of the path that is not there. Whatever precedes the
    // guest's part (the container's directory) is.
    let mut start = hp.len.saturating_sub(guest_len + 1);
    while start > 0 && hp.buf[start] != b'/' {
        start -= 1;
    }
    while start < hp.len {
        while start < hp.len && hp.buf[start] == b'/' {
            start += 1;
        }
        let len = hp.buf[start..hp.len].iter().position(|&b| b == b'/');
        let end = len.map_or(hp.len, |l| start + l);
        if start == 0 || start == end {
            return;
        }
        let next = hp.buf[end];
        hp.buf[end] = 0;
        let ok = there(&hp.buf) || other_case(hp, start, end);
        hp.buf[end] = next;
        if !ok {
            return;
        }
        start = end;
    }
}

/// Replaces the last name of the path, `buf[start..end]`, with one that
/// differs in case only. False if there is none.
fn other_case(hp: &mut HostPath, start: usize, end: usize) -> bool {
    const DIR: u32 = O_DIRECTORY | O_CLOEXEC;
    let first = core::mem::replace(&mut hp.buf[start], 0);
    // SAFETY: valid NUL-terminated path: the directory, with its slash.
    let fd = unsafe { sys!(nr::OPENAT, AT_FDCWD, hp.ptr(), DIR, 0) };
    hp.buf[start] = first;
    if fd < 0 {
        return false;
    }
    let mut name = [0u8; 256];
    let want = end - start;
    let mut found = false;
    if want < name.len() {
        name[..want].copy_from_slice(&hp.buf[start..end]);
        #[repr(align(8))]
        struct Entries([u8; 2048]);
        let mut e = Entries([0; 2048]);
        loop {
            // SAFETY: valid fd and buffer.
            let n = unsafe { sys!(nr::GETDENTS64, fd, e.0.as_mut_ptr(), e.0.len()) };
            if n <= 0 {
                break;
            }
            if path::find_ignoring_case(&e.0[..n as usize], &name[..want], &mut hp.buf[start..end])
            {
                found = true;
                break;
            }
        }
    }
    // SAFETY: closes the descriptor opened above.
    unsafe { sys!(nr::CLOSE, fd) };
    found
}

/// Rewrites `/proc/1[/...]` to the host pid of the container's init.
fn map_pid1(g: &mut GuestPath) {
    let pid = st().init_pid;
    let is_pid1 = g.len >= 7 && &g.buf[..7] == b"/proc/1" && (g.len == 7 || g.buf[7] == b'/');
    if pid <= 1 || !is_pid1 {
        return;
    }
    let mut d = [0u8; 20];
    let digits = fmt_dec(pid as u64, &mut d);
    let tail = g.len - 7;
    if 6 + digits.len() + tail > PATH_MAX {
        return;
    }
    g.buf.copy_within(7..g.len, 6 + digits.len());
    g.buf[6..6 + digits.len()].copy_from_slice(digits);
    g.len = 6 + digits.len() + tail;
}

/// Translates an already normalised, absolute guest path.
pub fn xlate_abs(guest: &[u8], hp: &mut HostPath) -> Result<(), isize> {
    let n = path::to_host(st(), guest, &mut hp.buf[..HP_CAP - 1]).map_err(err)?;
    hp.buf[n] = 0;
    hp.len = n;
    Ok(())
}

// ---------------------------------------------------------------------------
// Metadata (SP4)
// ---------------------------------------------------------------------------

enum Target<'a> {
    Path(&'a HostPath, bool /* nofollow */),
    Fd(i32),
}

fn meta_get(t: &Target) -> Option<Meta> {
    let mut b = [0u8; META_LEN];
    let name = META_XATTR.as_ptr();
    // SAFETY: valid path/fd, name and buffer.
    let n = unsafe {
        match *t {
            Target::Path(hp, false) => sys!(nr::GETXATTR, hp.ptr(), name, b.as_mut_ptr(), b.len()),
            Target::Path(hp, true) => sys!(nr::LGETXATTR, hp.ptr(), name, b.as_mut_ptr(), b.len()),
            Target::Fd(fd) => sys!(nr::FGETXATTR, fd, name, b.as_mut_ptr(), b.len()),
        }
    };
    if n < 0 {
        None
    } else {
        nb_abi::meta_decode(&b[..n as usize])
    }
}

/// The guest owner and mode of the file at `hp`, following links, if it
/// has any recorded (exec's set-user-ID rule).
pub fn meta_of(hp: &HostPath) -> Option<Meta> {
    meta_get(&Target::Path(hp, false))
}

fn meta_set(t: &Target, m: &Meta) -> isize {
    let b = nb_abi::meta_encode(m);
    let name = META_XATTR.as_ptr();
    // SAFETY: valid path/fd, name and buffer.
    unsafe {
        match *t {
            Target::Path(hp, false) => sys!(nr::SETXATTR, hp.ptr(), name, b.as_ptr(), b.len(), 0),
            Target::Path(hp, true) => sys!(nr::LSETXATTR, hp.ptr(), name, b.as_ptr(), b.len(), 0),
            Target::Fd(fd) => sys!(nr::FSETXATTR, fd, name, b.as_ptr(), b.len(), 0),
        }
    }
}

fn new_meta(mode: u32) -> Meta {
    let c = &st().creds;
    Meta {
        kind: 0,
        mode: (mode & !st().umask & 0o7777) as u16,
        uid: c.fsuid,
        gid: c.fsgid,
        rdev: 0,
        nlink: 0,
    }
}

// Offsets shared by arm64 `struct stat` and arm32 `struct stat64`.
const ST_MODE: usize = 16;
const ST_NLINK: usize = 20;
const ST_UID: usize = 24;
const ST_GID: usize = 28;
const ST_RDEV: usize = 32;

/// Overlays guest metadata on a `struct stat` the kernel just filled.
///
/// # Safety
/// `buf` must point to a kernel-filled `struct stat` / `struct stat64`.
unsafe fn overlay_stat(buf: *mut u8, t: &Target) {
    // SAFETY: fixed offsets inside the caller's struct.
    unsafe {
        let mode = buf.add(ST_MODE).cast::<u32>();
        let real = mode.read_unaligned();
        let meta = if real & S_IFMT == S_IFLNK {
            None
        } else {
            meta_get(t)
        };
        let (uid, gid) = match meta {
            Some(m) => {
                let ty = match m.kind {
                    META_KIND_CHR => S_IFCHR,
                    META_KIND_BLK => S_IFBLK,
                    _ => real & S_IFMT,
                };
                mode.write_unaligned(ty | m.mode as u32);
                if m.kind == META_KIND_CHR || m.kind == META_KIND_BLK {
                    buf.add(ST_RDEV)
                        .cast::<u64>()
                        .write_unaligned(m.rdev as u64);
                }
                if m.nlink != 0 {
                    buf.add(ST_NLINK).cast::<u32>().write_unaligned(m.nlink);
                }
                (m.uid, m.gid)
            }
            None => (0, 0),
        };
        buf.add(ST_UID).cast::<u32>().write_unaligned(uid);
        buf.add(ST_GID).cast::<u32>().write_unaligned(gid);
    }
}

#[cfg(target_arch = "aarch64")]
const NR_FSTATAT: u32 = nr::NEWFSTATAT;
#[cfg(target_arch = "arm")]
const NR_FSTATAT: u32 = nr::FSTATAT64;
#[cfg(target_arch = "aarch64")]
const NR_FSTAT: u32 = nr::FSTAT;
#[cfg(target_arch = "arm")]
const NR_FSTAT: u32 = nr::FSTAT64;

/// Real mode and type of a host path, or a negative errno.
fn real_stat_mode(hp: &HostPath, nofollow: bool) -> Result<u32, isize> {
    let mut sb = [0u64; 32];
    let flags = if nofollow { AT_SYMLINK_NOFOLLOW } else { 0 };
    // SAFETY: valid path and a buffer larger than any struct stat.
    let r = unsafe { sys!(NR_FSTATAT, AT_FDCWD, hp.ptr(), sb.as_mut_ptr(), flags) };
    if r < 0 {
        return Err(r);
    }
    // SAFETY: the kernel filled the buffer.
    Ok(unsafe {
        sb.as_ptr()
            .cast::<u8>()
            .add(ST_MODE)
            .cast::<u32>()
            .read_unaligned()
    })
}

// ---------------------------------------------------------------------------
// Hard-link emulation (SP3 section 7)
// ---------------------------------------------------------------------------

/// If `hp` names a symlink into the link store, writes the store path to
/// `store` and returns true.
fn link_store(hp: &HostPath, store: &mut HostPath) -> bool {
    // SAFETY: valid path and buffer.
    let n = unsafe {
        sys!(
            nr::READLINKAT,
            AT_FDCWD,
            hp.ptr(),
            store.buf.as_mut_ptr(),
            HP_CAP - 1
        )
    };
    if n <= 0 {
        return false;
    }
    let n = n as usize;
    // A device node created by the guest (see mknodat).
    if store.buf[..n].starts_with(b"//dev/") {
        store.buf[n] = 0;
        store.len = n;
        return true;
    }
    let links = st().links.as_bytes();
    if links.is_empty()
        || n <= links.len() + 1
        || !store.buf[..n].starts_with(links)
        || store.buf[links.len()] != b'/'
    {
        return false;
    }
    store.buf[n] = 0;
    store.len = n;
    true
}

/// Drops one reference to a store file; removes it when none remain.
fn store_unref(store: &HostPath) {
    if store.bytes().starts_with(b"//dev/") {
        return; // a device-node link has no store file
    }
    let t = Target::Path(store, true);
    match meta_get(&t) {
        Some(mut m) if m.nlink > 1 => {
            m.nlink -= 1;
            meta_set(&t, &m);
        }
        _ => {
            // SAFETY: valid host path.
            unsafe { sys!(nr::UNLINKAT, AT_FDCWD, store.ptr(), 0) };
        }
    }
}

/// The open file a `linkat` names as its source, if it names one: `""`
/// with `AT_EMPTY_PATH`, or `/proc/self/fd/<n>`.
///
/// # Safety
/// `op` must be NULL or a guest string pointer.
unsafe fn link_source_fd(od: i32, op: *const u8, flags: u32) -> Option<i32> {
    // SAFETY: forwarded; unreadable memory is reported, not read.
    let s = unsafe { guest_str(op) }.ok()?;
    if s.is_empty() {
        return (flags & AT_EMPTY_PATH != 0).then_some(od);
    }
    let digits = s.strip_prefix(b"/proc/self/fd/")?;
    if digits.is_empty() || digits.len() > 9 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(digits.iter().fold(0i32, |v, &d| v * 10 + (d - b'0') as i32))
}

/// `linkat` from an open file (card C9): the way to give an `O_TMPFILE` a
/// name, as Android 9's `tombstoned` does with every tombstone. An app may
/// not make hard links, so the new name gets a copy of the contents and of
/// the guest owner and mode. Writes through the descriptor after the call
/// do not reach the copy; the pattern writes first and links last.
fn link_open_file(fd: i32, h2: &HostPath) -> R {
    if real_stat_mode(h2, true).is_ok() {
        return Err(err(EEXIST));
    }
    let mut path = *b"/proc/self/fd/\0\0\0\0\0\0\0\0\0\0\0";
    let mut d = [0u8; 20];
    let digits = fmt_dec(fd.max(0) as u64, &mut d);
    path[14..14 + digits.len()].copy_from_slice(digits);
    // A descriptor of its own to read from: the guest's may be write-only.
    // SAFETY: valid NUL-terminated path.
    let src = unsafe { sys!(nr::OPENAT, AT_FDCWD, path.as_ptr(), O_RDONLY | O_CLOEXEC, 0) };
    if src < 0 {
        return Err(src);
    }
    let src = src as i32;
    let m = meta_get(&Target::Fd(src)).unwrap_or_else(|| new_meta(0o600));
    // SAFETY: valid host path.
    let dst = unsafe {
        sys!(
            nr::OPENAT,
            AT_FDCWD,
            h2.ptr(),
            O_CREAT | O_EXCL | 1 /* O_WRONLY */ | O_CLOEXEC,
            nb_abi::real_mode(m.mode, false) as u32
        )
    };
    if dst < 0 {
        // SAFETY: our descriptor.
        unsafe { sys!(nr::CLOSE, src) };
        return Err(dst);
    }
    let dst = dst as i32;
    let mut buf = [0u8; 16384];
    let mut r = 0;
    loop {
        // SAFETY: our descriptors and buffer.
        let n = unsafe { sys!(nr::READ, src, buf.as_mut_ptr(), buf.len()) };
        if n <= 0 {
            r = n.min(0);
            break;
        }
        let mut off = 0;
        while off < n as usize {
            // SAFETY: as above.
            let w = unsafe { sys!(nr::WRITE, dst, buf.as_ptr().add(off), n as usize - off) };
            if w <= 0 {
                r = if w < 0 { w } else { err(EIO) };
                break;
            }
            off += w as usize;
        }
        if r < 0 {
            break;
        }
    }
    let mut m = m;
    m.nlink = 0;
    meta_set(&Target::Fd(dst), &m);
    // SAFETY: our descriptors.
    unsafe {
        sys!(nr::CLOSE, src);
        sys!(nr::CLOSE, dst);
    }
    if r < 0 {
        // SAFETY: valid host path; the half-written copy goes away.
        unsafe { sys!(nr::UNLINKAT, AT_FDCWD, h2.ptr(), 0) };
        return Err(r);
    }
    Ok(0)
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn linkat(od: i32, op: *const u8, nd: i32, np: *const u8, flags: u32) -> R {
    // SAFETY: forwarded.
    if let Some(fd) = unsafe { link_source_fd(od, op, flags) } {
        let (mut h2, mut g) = (HostPath::new(), GuestPath::new());
        // SAFETY: forwarded.
        unsafe { xlate(nd, np, &mut h2, &mut g)? };
        return link_open_file(fd, &h2);
    }
    let (mut h1, mut h2, mut g) = (HostPath::new(), HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe {
        xlate(od, op, &mut h1, &mut g)?;
        xlate(nd, np, &mut h2, &mut g)?;
    }
    let mut store = HostPath::new();
    if !link_store(&h1, &mut store) {
        let real = real_stat_mode(&h1, true)?;
        match real & S_IFMT {
            S_IFDIR | S_IFLNK => return Err(err(EPERM)),
            _ => {}
        }
        // The destination must not exist; check before converting the source.
        if real_stat_mode(&h2, true).is_ok() {
            return Err(err(EEXIST));
        }
        // Move the file into the store under a random id and leave a symlink.
        let links = st().links.as_bytes();
        let mut id = [0u8; 8];
        // SAFETY: valid buffer.
        unsafe { sys!(nr::GETRANDOM, id.as_mut_ptr(), id.len(), 0) };
        let mut n = links.len();
        store.buf[..n].copy_from_slice(links);
        store.buf[n] = b'/';
        n += 1;
        for b in id {
            store.buf[n] = HEX[(b >> 4) as usize];
            store.buf[n + 1] = HEX[(b & 15) as usize];
            n += 2;
        }
        store.buf[n] = 0;
        store.len = n;
        let mut m = load_or_default_meta(&Target::Path(&h1, true), real);
        m.nlink = 1;
        // SAFETY: valid host paths.
        unsafe {
            let r = sys!(nr::RENAMEAT, AT_FDCWD, h1.ptr(), AT_FDCWD, store.ptr());
            if r < 0 {
                return Err(r);
            }
            meta_set(&Target::Path(&store, true), &m);
            let r = sys!(nr::SYMLINKAT, store.ptr(), AT_FDCWD, h1.ptr());
            if r < 0 {
                // Undo so the original name keeps working.
                sys!(nr::RENAMEAT, AT_FDCWD, store.ptr(), AT_FDCWD, h1.ptr());
                return Err(r);
            }
        }
    }
    // SAFETY: valid host paths.
    let r = unsafe { sys!(nr::SYMLINKAT, store.ptr(), AT_FDCWD, h2.ptr()) };
    if r < 0 {
        return Err(r);
    }
    let t = Target::Path(&store, true);
    if let Some(mut m) = meta_get(&t) {
        m.nlink += 1;
        meta_set(&t, &m);
    }
    Ok(0)
}

const HEX: &[u8; 16] = b"0123456789abcdef";

// ---------------------------------------------------------------------------
// /proc self-view (SP2 section 4)
// ---------------------------------------------------------------------------

/// Splits `/proc/<who>/<leaf>`; `who` is `self`, `thread-self` or a pid.
fn proc_entry(g: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = g.strip_prefix(b"/proc/")?;
    let slash = rest.iter().position(|&b| b == b'/')?;
    let who = &rest[..slash];
    if who == b"self"
        || who == b"thread-self"
        || (!who.is_empty() && who.iter().all(u8::is_ascii_digit))
    {
        Some((who, &rest[slash + 1..]))
    } else {
        None
    }
}

/// `/proc/<who>/exe`, followed: the guest program in place of the loader.
/// Android 15's linker finds its program with `realpath`, which opens the
/// link and compares that file with the one its name leads to. A program
/// that is gone leaves the paths as they are.
fn follow_exe(hp: &mut HostPath, g: &mut GuestPath) {
    if !g.bytes().ends_with(b"/exe") {
        return;
    }
    let Some((who, b"exe")) = proc_entry(g.bytes()) else {
        return;
    };
    let mut d = [0u8; 20];
    // SAFETY: getpid has no arguments.
    let own = fmt_dec(unsafe { sys!(nr::GETPID) } as u64, &mut d);
    let mut cmd = [0u8; 8192];
    // An app's command line is its name, no longer the loader's.
    let exe = if who == b"self" || who == b"thread-self" || who == own {
        st().exe.as_bytes()
    } else {
        match guest_cmdline(who, &mut cmd) {
            Some((_, exe)) => exe,
            None => return,
        }
    };
    let mut to = HostPath::new();
    if exe.len() > g.buf.len() || xlate_abs(exe, &mut to).is_err() {
        return;
    }
    // SAFETY: valid host path.
    if unsafe { sys!(nr::FACCESSAT, AT_FDCWD, to.ptr(), 0) } != 0 {
        return;
    }
    *hp = to;
    g.buf[..exe.len()].copy_from_slice(exe);
    g.len = exe.len();
}

/// True for `/proc/1/ns/mnt`, also with the init's pid on the phone.
fn is_init_mount_ns(g: &[u8]) -> bool {
    let mut d = [0u8; 20];
    matches!(proc_entry(g), Some((who, b"ns/mnt"))
        if who == b"1" || who == fmt_dec(st().init_pid.max(1) as u64, &mut d))
}

/// The init's two mount namespaces (Android 10 and later): "bootstrap", in
/// which it starts, and "default", which it makes with `unshare` and enters
/// once /data is there. Here both are the app's own, but Android 15's init
/// starts netd only when it finds itself in the default one, so each has a
/// name of its own.
static IN_DEFAULT_NS: AtomicBool = AtomicBool::new(false);
/// How the kernel shows their descriptors in `/proc/<pid>/fd`.
const NS_LINK: &[u8] = b"/memfd:nb-mntns-";
const NS_DEFAULT: &[u8] = b"/memfd:nb-mntns-default";
const CLONE_NEWNS: usize = 0x20000;

/// The caller is the guest's init and keeps its namespaces apart.
fn has_two_ns() -> bool {
    // SAFETY: getpid has no arguments.
    apexd() && unsafe { sys!(nr::GETPID) } == st().init_pid as isize
}

/// `unshare`: nothing but the init's own view changes.
pub fn unshare(flags: usize) -> isize {
    if flags & CLONE_NEWNS != 0 && has_two_ns() {
        IN_DEFAULT_NS.store(true, Ordering::Relaxed);
    }
    0
}

/// `setns` with a descriptor from [`openat`].
pub fn setns(fd: i32) -> isize {
    if has_two_ns() && crate::ashmem::is_memfd(fd, NS_LINK) {
        IN_DEFAULT_NS.store(crate::ashmem::is_memfd(fd, NS_DEFAULT), Ordering::Relaxed);
    }
    0
}

/// A descriptor of the init's current mount namespace.
fn open_ns(flags: u32) -> isize {
    const MFD_CLOEXEC: u32 = 1;
    let name = if IN_DEFAULT_NS.load(Ordering::Relaxed) {
        c"nb-mntns-default"
    } else {
        c"nb-mntns-bootstrap"
    };
    let f = if flags & O_CLOEXEC != 0 {
        MFD_CLOEXEC
    } else {
        0
    };
    // SAFETY: valid NUL-terminated name.
    unsafe { sys!(nr::MEMFD_CREATE, name.as_ptr(), f) }
}

fn is_loader(p: &[u8]) -> bool {
    !p.is_empty() && (p == st().loader64.as_bytes() || p == st().loader32.as_bytes())
}

/// Reads `/proc/<who>/cmdline` and, if that process runs under the loader,
/// returns the guest's own argv bytes and the guest program path.
fn guest_cmdline<'a>(who: &[u8], buf: &'a mut [u8; 8192]) -> Option<(&'a [u8], &'a [u8])> {
    let mut name = [0u8; 48];
    let mut n = 0;
    for part in [b"/proc/" as &[u8], who, b"/cmdline\0"] {
        if n + part.len() > name.len() {
            return None;
        }
        name[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    // SAFETY: valid path and buffer.
    let len = unsafe {
        let fd = sys!(nr::OPENAT, AT_FDCWD, name.as_ptr(), O_RDONLY | O_CLOEXEC);
        if fd < 0 {
            return None;
        }
        let r = sys!(nr::READ, fd, buf.as_mut_ptr(), buf.len());
        sys!(nr::CLOSE, fd);
        r
    };
    if len <= 0 {
        return None;
    }
    let mut data = &buf[..len as usize];
    let mut a0 = data.iter().position(|&b| b == 0)?;
    // A process under nb-a32 (card Y6): `nb-a32 [--filter FD] loader ...`.
    let a32 = st().a32.as_bytes();
    if !a32.is_empty() && &data[..a0] == a32 {
        data = &data[a0 + 1..];
        a0 = data.iter().position(|&b| b == 0)?;
        if &data[..a0] == b"--filter" {
            data = &data[a0 + 1..];
            let fd_end = data.iter().position(|&b| b == 0)?;
            data = &data[fd_end + 1..];
            a0 = data.iter().position(|&b| b == 0)?;
        }
    }
    if !is_loader(&data[..a0]) {
        return None;
    }
    let rest = &data[a0 + 1..];
    let a1 = rest.iter().position(|&b| b == 0)?;
    let spec = &rest[..a1];
    let colon = spec.iter().position(|&b| b == b':')?;
    Some((&rest[a1 + 1..], &spec[colon + 1..]))
}

/// Fake selinuxfs "transaction" files. The guest writes a query and reads
/// the answer from the same descriptor. The descriptor returned here is a
/// pipe opened read-write and pre-filled with a permissive answer: the
/// guest's query lands behind it and is never read, because every answer is
/// NUL-terminated or parsed field by field.
///
/// Plain files of the fake selinuxfs (`enforce`, `policyvers`, ...) are real
/// files in the container, set up by the supervisor.
fn open_selinux_transaction(leaf: &[u8], flags: u32) -> Option<isize> {
    // A policy load writes the whole policy at once (Android 5.1's init,
    // which has no second stage: about 120 KB), more than a pipe holds, so
    // the write blocked for good. It only writes: /dev/null takes it all.
    if leaf == b"load" {
        // SAFETY: plain syscall on a constant path.
        return Some(unsafe {
            sys!(
                nr::OPENAT,
                AT_FDCWD,
                c"/dev/null".as_ptr(),
                2 /* O_RDWR */ | (flags & O_CLOEXEC)
            )
        });
    }
    let reply: &[u8] = match leaf {
        // Any context that differs from the caller's own.
        b"create" | b"member" | b"relabel" => b"u:r:nestbox:s0\0",
        // allowed decided auditallow auditdeny seqno flags
        b"access" => b"ffffffff ffffffff 0 ffffffff 1 0\0",
        // check_context and policy load only write.
        b"context" | b"user" => b"",
        _ => return None,
    };
    let mut fds = [0i32; 2];
    // SAFETY: plain syscalls on local buffers.
    unsafe {
        let r = sys!(nr::PIPE2, fds.as_mut_ptr(), O_CLOEXEC);
        if r < 0 {
            return Some(r);
        }
        if !reply.is_empty() {
            sys!(nr::WRITE, fds[1], reply.as_ptr(), reply.len());
        }
        let mut link = [0u8; 40];
        let mut d = [0u8; 20];
        let digits = fmt_dec(fds[0] as u64, &mut d);
        let prefix = b"/proc/self/fd/";
        link[..prefix.len()].copy_from_slice(prefix);
        link[prefix.len()..prefix.len() + digits.len()].copy_from_slice(digits);
        let fd = sys!(
            nr::OPENAT,
            AT_FDCWD,
            link.as_ptr(),
            2 /* O_RDWR */ | (flags & O_CLOEXEC)
        );
        sys!(nr::CLOSE, fds[0]);
        sys!(nr::CLOSE, fds[1]);
        Some(fd)
    }
}

/// `statfs`: the fake selinuxfs must carry the real one's magic number or
/// libselinux ignores it.
///
/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn statfs(n: u32, a: &[usize; 6]) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(AT_FDCWD, a[0] as *const u8, &mut hp, &mut g)? };
    let mut b = *a;
    b[0] = hp.ptr() as usize;
    // SAFETY: arguments other than the path are the guest's own.
    let r = unsafe { raw(n as usize, &b) };
    let gb = g.bytes();
    if r == 0 && (gb == b"/sys/fs/selinux" || gb.starts_with(b"/sys/fs/selinux/")) {
        const SELINUX_MAGIC: u32 = 0xf97c_ff8c;
        // The buffer is the last argument: statfs(path, buf) on arm64,
        // statfs64(path, size, buf) on arm32. f_type is its first field.
        let buf = if n == nr::STATFS { a[1] } else { a[2] } as *mut u8;
        // SAFETY: the kernel just filled this buffer.
        unsafe {
            #[cfg(target_pointer_width = "64")]
            buf.cast::<u64>().write_unaligned(SELINUX_MAGIC as u64);
            #[cfg(target_pointer_width = "32")]
            buf.cast::<u32>().write_unaligned(SELINUX_MAGIC);
        }
    }
    Ok(r)
}

/// `/proc/sys` overlay: values the guest writes are kept in the container's
/// `procsys` directory and read back from there; everything else is read
/// from the host. Returns `None` to fall through to the host file.
fn open_procsys(rest: &[u8], flags: u32, writing: bool) -> Option<isize> {
    let base = st().sock_dir.as_bytes();
    let mid = b"/../procsys/";
    let mut p = [0u8; 600];
    if base.len() + mid.len() + rest.len() + 1 > p.len() {
        return None;
    }
    let mut n = 0;
    for part in [base, mid, rest] {
        p[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    // SAFETY: p is NUL-terminated (zero-initialised, length checked).
    unsafe {
        if !writing {
            let fd = sys!(nr::OPENAT, AT_FDCWD, p.as_ptr(), flags);
            return if fd >= 0 { Some(fd) } else { None };
        }
        // Create the parent directories of the fake file on first write.
        let start = base.len() + mid.len();
        for i in start..n {
            if p[i] == b'/' {
                p[i] = 0;
                sys!(nr::MKDIRAT, AT_FDCWD, p.as_ptr(), 0o755);
                p[i] = b'/';
            }
        }
        Some(sys!(
            nr::OPENAT,
            AT_FDCWD,
            p.as_ptr(),
            flags | O_CREAT,
            0o644
        ))
    }
}

/// `epoll_ctl(EPOLL_CTL_ADD)` (trapped for that operation only). The kernel
/// refuses regular files with EPERM; the `/proc` files the shim serves are
/// memfds or files in the container directory, where the guest expects
/// pollable proc files: Android 11's init watches `/proc/mounts`
/// (`MountHandler`) and stops when it cannot. Those are taken and never
/// report an event, as the guest's mounts do not change behind it.
///
/// # Safety
/// The arguments are the guest's.
pub unsafe fn epoll_add(a: &[usize; 6]) -> isize {
    // SAFETY: the guest's arguments, passed on unchanged.
    let r = unsafe { sys!(nr::EPOLL_CTL, a[0], a[1], a[2], a[3]) };
    if r != err(EPERM) {
        return r;
    }
    let mut host = [0u8; PATH_MAX + 1];
    let host = fd_path(a[2], &mut host);
    if host.is_empty() {
        return r;
    }
    let root = st().root.as_bytes();
    let in_root = host.starts_with(root) && host.get(root.len()).is_none_or(|&c| c == b'/');
    if host.starts_with(b"/memfd:") || (host.starts_with(b"/") && !in_root) {
        0
    } else {
        r
    }
}

/// Opens a memfd holding `/proc/<who>/cmdline` as the guest should see it.
fn open_cmdline(who: &[u8], flags: u32) -> Option<isize> {
    let mut buf = [0u8; 8192];
    let (args, _) = guest_cmdline(who, &mut buf)?;
    // SAFETY: plain syscalls on our own buffer.
    unsafe {
        let fd = sys!(
            nr::MEMFD_CREATE,
            c"cmdline".as_ptr(),
            if flags & O_CLOEXEC != 0 { 1 } else { 0 }
        );
        if fd < 0 {
            return Some(fd);
        }
        sys!(nr::WRITE, fd, args.as_ptr(), args.len());
        sys!(nr::LSEEK, fd, 0, 0, 0, 0);
        Some(fd)
    }
}

/// Opens a memfd holding `/proc/<who>/status` with the guest's uids and
/// gids in its `Uid:` and `Gid:` lines (card E11). The kernel shows the host
/// app's; Android 11's ActivityManager checks a provider's process with
/// `Process.getUidForPid` and, seeing system_server as uid 10077, took it
/// for dead and detached the settings provider from every client.
///
/// `host` is the translated path (so `/proc/1` is the container's init);
/// the process is the one the file's `Tgid:` line names. `None` for a
/// process that is not a guest.
fn open_status(host: *const u8, flags: u32) -> Option<isize> {
    let mut buf = [0u8; 4096];
    // SAFETY: valid path and buffer.
    let len = unsafe {
        let fd = sys!(nr::OPENAT, AT_FDCWD, host, O_RDONLY | O_CLOEXEC);
        if fd < 0 {
            return None;
        }
        let r = sys!(nr::READ, fd, buf.as_mut_ptr(), buf.len());
        sys!(nr::CLOSE, fd);
        r
    };
    if len <= 0 || len as usize == buf.len() {
        return None;
    }
    let data = &buf[..len as usize];
    let field = |name: &[u8]| -> Option<&[u8]> {
        data.split(|&b| b == b'\n')
            .find_map(|l| l.strip_prefix(name))
            .map(|v| v.trim_ascii())
    };
    let mut tgid: i32 = 0;
    for &c in field(b"Tgid:")? {
        if !c.is_ascii_digit() {
            return None;
        }
        tgid = tgid.checked_mul(10)?.checked_add((c - b'0') as i32)?;
    }
    let c = crate::net::peer_creds(tgid)?;
    let mut out = [0u8; 4096 + 128];
    let mut n = 0;
    let mut put = |s: &[u8]| {
        out[n..n + s.len()].copy_from_slice(s);
        n += s.len();
    };
    for line in data.split_inclusive(|&b| b == b'\n') {
        let ids = if line.starts_with(b"Uid:") {
            Some((b"Uid:" as &[u8], [c.ruid, c.euid, c.suid, c.fsuid]))
        } else if line.starts_with(b"Gid:") {
            Some((b"Gid:" as &[u8], [c.rgid, c.egid, c.sgid, c.fsgid]))
        } else {
            None
        };
        match ids {
            Some((tag, v)) => {
                put(tag);
                for id in v {
                    let mut d = [0u8; 20];
                    put(b"\t");
                    put(fmt_dec(id as u64, &mut d));
                }
                put(b"\n");
            }
            None => put(line),
        }
    }
    // SAFETY: plain syscalls on our own buffer.
    unsafe {
        let fd = sys!(
            nr::MEMFD_CREATE,
            c"status".as_ptr(),
            if flags & O_CLOEXEC != 0 { 1 } else { 0 }
        );
        if fd < 0 {
            return Some(fd);
        }
        sys!(nr::WRITE, fd, out.as_ptr(), n);
        sys!(nr::LSEEK, fd, 0, 0, 0, 0);
        Some(fd)
    }
}

/// Opens a memfd holding `/proc/cpuinfo` as an ARMv7 kernel shows it, for
/// 32-bit guest programs ([`crate::cpuinfo`]). `None`: open the real one.
#[cfg(target_arch = "arm")]
fn open_cpuinfo(flags: u32) -> Option<isize> {
    let mut buf = [0u8; 8192];
    let mut n = 0;
    // SAFETY: plain syscalls on our own buffer.
    unsafe {
        let fd = sys!(
            nr::OPENAT,
            AT_FDCWD,
            c"/proc/cpuinfo".as_ptr(),
            O_RDONLY | O_CLOEXEC
        );
        if fd < 0 {
            return None;
        }
        while n < buf.len() {
            let r = sys!(nr::READ, fd, buf.as_mut_ptr().add(n), buf.len() - n);
            if r <= 0 {
                break;
            }
            n += r as usize;
        }
        sys!(nr::CLOSE, fd);
        if n == 0 {
            return None;
        }
        crate::cpuinfo::to_armv7(&mut buf[..n]);
        let out = sys!(
            nr::MEMFD_CREATE,
            c"cpuinfo".as_ptr(),
            if flags & O_CLOEXEC != 0 { 1 } else { 0 }
        );
        if out < 0 {
            return None;
        }
        let first = crate::cpuinfo::FIRST;
        sys!(nr::WRITE, out, first.as_ptr(), first.len());
        sys!(nr::WRITE, out, buf.as_ptr(), n);
        sys!(nr::LSEEK, out, 0, 0, 0, 0);
        Some(out)
    }
}

// ---------------------------------------------------------------------------
// Syscall handlers. All are `unsafe` because they dereference guest pointers.
// ---------------------------------------------------------------------------

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn openat(dirfd: i32, p: *const u8, flags: u32, mode: u32) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    if flags & O_NOFOLLOW == 0 {
        follow_exe(&mut hp, &mut g);
    }
    if let Some((who, b"cmdline")) = proc_entry(g.bytes())
        && let Some(fd) = open_cmdline(who, flags)
    {
        return Ok(fd);
    }
    if let Some((_, leaf)) = proc_entry(g.bytes())
        && (leaf == b"status" || (leaf.starts_with(b"task/") && leaf.ends_with(b"/status")))
        && flags & 3 == O_RDONLY
        && let Some(fd) = open_status(hp.ptr(), flags)
    {
        return Ok(fd);
    }
    #[cfg(target_arch = "arm")]
    if g.bytes() == b"/proc/cpuinfo"
        && flags & 3 == O_RDONLY
        && let Some(fd) = open_cpuinfo(flags)
    {
        return Ok(fd);
    }
    // The phone refuses an app these; `setns` is accepted and ignored.
    if matches!(proc_entry(g.bytes()), Some((_, b"ns/mnt"))) {
        if has_two_ns() {
            return Ok(open_ns(flags));
        }
        // SAFETY: valid path.
        return Ok(unsafe { sys!(nr::OPENAT, AT_FDCWD, c"/dev/null".as_ptr(), flags, 0) });
    }
    if let Some(c) = crate::binder::context_of_path(g.bytes()) {
        return Ok(crate::binder::open(c, flags));
    }
    if g.bytes() == b"/dev/ashmem" {
        return Ok(crate::ashmem::open(flags));
    }
    if crate::ion::is_device(g.bytes()) {
        return Ok(crate::ion::open(flags));
    }
    if apexd() && crate::loopdev::is_device(g.bytes()) {
        return Ok(crate::loopdev::open(flags));
    }
    // The emulator's devices, for the ROMs made for it (card E0). Without
    // the profile they are ordinary paths, and do not exist.
    let goldfish = st().profile & nb_abi::PROFILE_GOLDFISH != 0;
    if goldfish && crate::gfpipe::is_device(g.bytes()) {
        return Ok(crate::gfpipe::open(flags));
    }
    // Emulated storage of Android 11 and later; the older ones' daemon uses
    // sdcardfs, and Android 4.4 and 5 have a storage of their own.
    if goldfish && g.bytes() == b"/dev/fuse" && st().profile & nb_abi::PROFILE_VOLD_STUB == 0 {
        return Ok(crate::gfpipe::descriptor_from(
            flags,
            b"pipe:nestbox:fuse\0",
        ));
    }
    // A file of AppFuse's, which vold opens for an app.
    if let Some(file) = g.bytes().strip_prefix(APPFUSE)
        && file.contains(&b'/')
        && file.len() < 64
    {
        return Ok(open_appfuse(file, flags));
    }
    if goldfish && crate::gfas::is_device(g.bytes()) {
        return Ok(crate::gfas::open(flags));
    }
    if goldfish && g.bytes() == b"/dev/eac" {
        return Ok(crate::dev::open_eac(flags));
    }
    if g.bytes() == b"/dev/nbpcm" {
        return Ok(crate::dev::open_pcm(flags));
    }
    // Android 4.4's log devices (card E4), served by the supervisor.
    if st().profile & nb_abi::PROFILE_LEGACY_LOGGER != 0
        && let Some(name) = g.bytes().strip_prefix(b"/dev/log/")
    {
        return Ok(crate::dev::open_log(name, flags));
    }
    if crate::dev::is_input(g.bytes()) {
        return Ok(crate::dev::open_input(flags));
    }
    if g.bytes() == b"/dev/graphics/fb0" {
        return Ok(crate::fbdev::open(flags));
    }
    let writing = flags & 3 != 0;
    if let Some(group) = crate::cgroup::list_of(g.bytes()) {
        if writing {
            crate::cgroup::joined(group);
        } else {
            // SAFETY: valid host path; the folder's file says the group is there.
            let r = unsafe { sys!(nr::FACCESSAT, AT_FDCWD, hp.ptr(), 0) };
            if r == 0 {
                return Ok(crate::cgroup::open_list(group, flags));
            }
        }
    }
    if !writing && let Some((group, tail)) = crate::cgroup::events_of(g.bytes()) {
        let mut folder = [0u8; nb_abi::PATH_MAX + 32];
        let host = hp.bytes();
        let len = host.len() - tail;
        folder[..len].copy_from_slice(&host[..len]);
        // SAFETY: valid NUL-terminated path.
        if unsafe { sys!(nr::FACCESSAT, AT_FDCWD, folder.as_ptr(), 0) } == 0 {
            return Ok(crate::cgroup::open_events(group, flags));
        }
    }
    if let Some((_, leaf)) = proc_entry(g.bytes()) {
        // SELinux process attributes (setexeccon and friends) cannot be
        // written by an app. Accept and discard.
        let is_attr = leaf.starts_with(b"attr/")
            || (leaf.starts_with(b"task/") && leaf.windows(6).any(|w| w == b"/attr/"));
        if writing && is_attr {
            // SAFETY: valid NUL-terminated path.
            return Ok(unsafe {
                sys!(
                    nr::OPENAT,
                    AT_FDCWD,
                    c"/dev/null".as_ptr(),
                    flags & !(O_CREAT | O_EXCL)
                )
            });
        }
    }
    // The host's trace buffer. Android 11's atrace opens it in every process
    // (an app may write it, but may not stat it), and the zygote, which
    // stats each descriptor it passes to a child, then aborts (card E11).
    // The guest's trace events go nowhere.
    if matches!(
        g.bytes(),
        b"/sys/kernel/tracing/trace_marker" | b"/sys/kernel/debug/tracing/trace_marker"
    ) {
        // SAFETY: valid NUL-terminated path.
        return Ok(unsafe {
            sys!(
                nr::OPENAT,
                AT_FDCWD,
                c"/dev/null".as_ptr(),
                flags & !(O_CREAT | O_EXCL)
            )
        });
    }
    if let Some(leaf) = g.bytes().strip_prefix(b"/sys/fs/selinux/") {
        if let Some(fd) = open_selinux_transaction(leaf, flags) {
            return Ok(fd);
        }
    }
    if let Some(rest) = g.bytes().strip_prefix(b"/proc/sys/") {
        if let Some(fd) = open_procsys(rest, flags, writing) {
            return Ok(fd);
        }
    }
    // The kernel log is a plain file on the host; every writer must append.
    let flags = if g.bytes() == b"/dev/kmsg" || g.bytes() == b"/dev/__kmsg__" {
        flags | O_APPEND
    } else {
        flags
    };
    let creating = flags & (O_CREAT | O_TMPFILE_BIT) != 0;
    let m = new_meta(mode);
    let rmode = if creating {
        nb_abi::real_mode(m.mode, false) as u32
    } else {
        0
    };
    // SAFETY: valid host path.
    let mut fd = unsafe { sys!(nr::OPENAT, AT_FDCWD, hp.ptr(), flags, rmode) };
    if (fd == err(ELOOP) || fd == err(ENOTDIR))
        && flags & O_NOFOLLOW != 0
        && may_be_mount_point(g.bytes())
        && is_mount_link(&hp)
    {
        // SAFETY: valid host path.
        fd = unsafe { sys!(nr::OPENAT, AT_FDCWD, hp.ptr(), flags & !O_NOFOLLOW, rmode) };
    }
    if fd == err(ELOOP) && flags & O_NOFOLLOW != 0 {
        // An emulated hard link is a symlink on the host; open what it names.
        let mut store = HostPath::new();
        if link_store(&hp, &mut store) {
            // SAFETY: valid host path.
            fd = unsafe {
                sys!(
                    nr::OPENAT,
                    AT_FDCWD,
                    store.ptr(),
                    flags & !O_NOFOLLOW,
                    rmode
                )
            };
        }
    }
    if fd >= 0 && creating && meta_get(&Target::Fd(fd as i32)).is_none() {
        // Only a file this call created is empty and unlabelled (SP4 section 4).
        let mut sb = [0u64; 32];
        // SAFETY: valid fd and buffer.
        let r = unsafe { sys!(NR_FSTAT, fd, sb.as_mut_ptr()) };
        // st_size is at offset 48 in both layouts.
        if r == 0 && sb[6] == 0 {
            meta_set(&Target::Fd(fd as i32), &m);
        }
    }
    Ok(fd)
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn fstatat(dirfd: i32, p: *const u8, buf: *mut u8, flags: u32) -> R {
    // SAFETY: p is checked for NULL before the read.
    if p.is_null() || (flags & AT_EMPTY_PATH != 0 && unsafe { *p } == 0) {
        // SAFETY: forwarded.
        return unsafe { fstat(dirfd, buf) };
    }
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    let nofollow = flags & AT_SYMLINK_NOFOLLOW != 0;
    if !nofollow {
        follow_exe(&mut hp, &mut g);
    }
    // SAFETY: valid host path; buf belongs to the guest.
    let r = unsafe {
        sys!(
            NR_FSTATAT,
            AT_FDCWD,
            hp.ptr(),
            buf,
            flags & AT_SYMLINK_NOFOLLOW
        )
    };
    if r == 0 && may_be_mount_point(g.bytes()) && is_mount_link(&hp) {
        // A mount point: the directory mounted there.
        // SAFETY: valid host path; buf belongs to the guest.
        unsafe {
            let r = sys!(NR_FSTATAT, AT_FDCWD, hp.ptr(), buf, 0);
            if r == 0 {
                // A bind within one file system keeps its device.
                if g.bytes() != USER_0 {
                    let dev = buf.cast::<u64>();
                    dev.write_unaligned(dev.read_unaligned() ^ MOUNT_DEV_FLIP);
                }
                overlay_stat(buf, &Target::Path(&hp, false));
            }
            return Ok(r);
        }
    }
    if r == 0 {
        // SAFETY: the kernel filled buf.
        unsafe {
            let mut store = HostPath::new();
            if nofollow
                && buf.add(ST_MODE).cast::<u32>().read_unaligned() & S_IFMT == S_IFLNK
                && link_store(&hp, &mut store)
            {
                // An emulated hard link: report the file it stands for.
                let r = sys!(NR_FSTATAT, AT_FDCWD, store.ptr(), buf, 0);
                if r == 0 {
                    overlay_stat(buf, &Target::Path(&store, true));
                }
                return Ok(r);
            }
            overlay_stat(buf, &Target::Path(&hp, nofollow));
        }
    }
    Ok(r)
}

/// The host path the kernel gives for descriptor `fd`; empty if none.
pub(crate) fn fd_path(fd: usize, host: &mut [u8; PATH_MAX + 1]) -> &[u8] {
    let mut d = [0u8; 20];
    let digits = fmt_dec(fd as u64, &mut d);
    let mut link = [0u8; 40];
    let p = b"/proc/self/fd/";
    link[..p.len()].copy_from_slice(p);
    link[p.len()..p.len() + digits.len()].copy_from_slice(digits);
    // SAFETY: valid NUL-terminated path and output buffer.
    let n = unsafe {
        sys!(
            nr::READLINKAT,
            AT_FDCWD,
            link.as_ptr(),
            host.as_mut_ptr(),
            host.len()
        )
    };
    &host[..n.max(0) as usize]
}

/// True if `fd`, a directory, is `/proc/<pid>` of a process that runs as the
/// system. Android 9's vold mounts AppFuse only for that owner. Other
/// processes' folders stay root's, as they always were here: vold looks for
/// an app's to change its view of the storage, which the guest has not.
fn is_system_proc(fd: i32) -> bool {
    let mut host = [0u8; PATH_MAX + 1];
    let Some(pid) = fd_path(fd as usize, &mut host).strip_prefix(b"/proc/") else {
        return false;
    };
    if pid.is_empty() || pid.len() > 9 || !pid.iter().all(u8::is_ascii_digit) {
        return false;
    }
    let pid = pid.iter().fold(0, |n, c| n * 10 + (c - b'0') as i32);
    crate::net::peer_creds(pid).is_some_and(|c| c.euid == AID_SYSTEM)
}

const AID_SYSTEM: u32 = 1000;

/// # Safety
/// `buf` must be a writable `struct stat`.
pub unsafe fn fstat(fd: i32, buf: *mut u8) -> R {
    // SAFETY: forwarded.
    let r = unsafe { sys!(NR_FSTAT, fd, buf) };
    if r == 0 {
        // SAFETY: the kernel filled buf; fixed offsets inside it.
        unsafe {
            let mode = buf.add(ST_MODE).cast::<u32>();
            let unlinked_file = mode.read_unaligned() & S_IFMT == S_IFREG
                && buf.add(ST_NLINK).cast::<u32>().read_unaligned() == 0;
            if unlinked_file && crate::ashmem::is_region(fd) {
                // An emulated ashmem region must look like the device.
                mode.write_unaligned(S_IFCHR | 0o666);
                buf.add(ST_RDEV)
                    .cast::<u64>()
                    .write_unaligned(crate::ashmem::RDEV);
                buf.add(ST_UID).cast::<u32>().write_unaligned(0);
                buf.add(ST_GID).cast::<u32>().write_unaligned(0);
            } else {
                overlay_stat(buf, &Target::Fd(fd));
                // Only /proc has directories of this mode without a size.
                const ST_SIZE: usize = 48;
                if mode.read_unaligned() == S_IFDIR | 0o555
                    && buf.add(ST_SIZE).cast::<u64>().read_unaligned() == 0
                    && is_system_proc(fd)
                {
                    buf.add(ST_UID).cast::<u32>().write_unaligned(AID_SYSTEM);
                    buf.add(ST_GID).cast::<u32>().write_unaligned(AID_SYSTEM);
                }
            }
        }
    }
    Ok(r)
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn statx(dirfd: i32, p: *const u8, flags: u32, mask: u32, buf: *mut u8) -> R {
    // SAFETY: p is checked for NULL before the read.
    let empty = p.is_null() || (flags & AT_EMPTY_PATH != 0 && unsafe { *p } == 0);
    let mut hp = HostPath::new();
    let (r, t) = if empty {
        // SAFETY: forwarded unchanged.
        (
            unsafe { sys!(nr::STATX, dirfd, p, flags, mask, buf) },
            Target::Fd(dirfd),
        )
    } else {
        let mut g = GuestPath::new();
        // SAFETY: forwarded.
        unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
        if flags & AT_SYMLINK_NOFOLLOW == 0 {
            follow_exe(&mut hp, &mut g);
        }
        // SAFETY: valid host path.
        let r = unsafe { sys!(nr::STATX, AT_FDCWD, hp.ptr(), flags, mask, buf) };
        (r, Target::Path(&hp, flags & AT_SYMLINK_NOFOLLOW != 0))
    };
    if r == 0 {
        // struct statx: stx_uid @20, stx_gid @24, stx_mode @28 (u16).
        // SAFETY: the kernel filled buf.
        unsafe {
            let mode = buf.add(28).cast::<u16>();
            let real = mode.read_unaligned() as u32;
            let meta = if real & S_IFMT == S_IFLNK {
                None
            } else {
                meta_get(&t)
            };
            let (uid, gid) = match meta {
                Some(m) => {
                    let ty = match m.kind {
                        META_KIND_CHR => S_IFCHR,
                        META_KIND_BLK => S_IFBLK,
                        _ => real & S_IFMT,
                    };
                    mode.write_unaligned((ty | m.mode as u32) as u16);
                    (m.uid, m.gid)
                }
                None => (0, 0),
            };
            buf.add(20).cast::<u32>().write_unaligned(uid);
            buf.add(24).cast::<u32>().write_unaligned(gid);
        }
    }
    Ok(r)
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn faccessat(dirfd: i32, p: *const u8, mode: u32) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    // SAFETY: valid host path.
    let r = unsafe { sys!(nr::FACCESSAT, AT_FDCWD, hp.ptr(), mode) };
    if r == 0 && mode & W_OK != 0 && apexd() && denies_writing(g.bytes(), &hp) {
        return Err(err(EACCES));
    }
    Ok(r)
}

const W_OK: u32 = 2;

/// Android 14's ART does not load code from a file that the app could write,
/// and asks `access`. The phone lets the guest write every file of the
/// container, so for the files of the system and of apps an app's question
/// is answered from the owner and mode the guest sees, as is that of Android's
/// own apps, some of which are system users. Folders, storage and programs
/// that run as root get the phone's answer.
fn denies_writing(guest: &[u8], hp: &HostPath) -> bool {
    const PLACES: &[&[u8]] = &[
        b"/system/",
        b"/system_ext/",
        b"/product/",
        b"/vendor/",
        b"/apex/",
        b"/data/app/",
        b"/data/data/",
        b"/data/user/",
        b"/data/user_de/",
    ];
    st().creds.ruid != 0
        && PLACES.iter().any(|d| guest.starts_with(d))
        && real_stat_mode(hp, false).is_ok_and(|m| m & S_IFMT == S_IFREG)
        && !nb_abi::may_write(&st().creds, meta_of(hp).as_ref())
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn readlinkat(dirfd: i32, p: *const u8, buf: *mut u8, size: usize) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    let mut out = [0u8; PATH_MAX + 1];
    let mut n: usize;
    let mut cmd = [0u8; 8192];
    let proc_exe = match proc_entry(g.bytes()) {
        Some((who, b"exe")) => guest_cmdline(who, &mut cmd).map(|(_, exe)| exe),
        _ => None,
    };
    if let Some(exe) = proc_exe {
        // SP2 section 4: the guest program, not the loader.
        let len = exe.len().min(PATH_MAX);
        out[..len].copy_from_slice(&exe[..len]);
        n = len;
    } else {
        let mut raw = [0u8; PATH_MAX + 1];
        // SAFETY: valid host path and buffer.
        let r = unsafe {
            sys!(
                nr::READLINKAT,
                AT_FDCWD,
                hp.ptr(),
                raw.as_mut_ptr(),
                raw.len()
            )
        };
        if r < 0 {
            return Err(r);
        }
        n = r as usize;
        let links = st().links.as_bytes();
        if raw[..n].starts_with(b"//dev/")
            || (!links.is_empty()
                && raw[..n].starts_with(links)
                && raw.get(links.len()) == Some(&b'/'))
        {
            return Err(err(EINVAL)); // an emulated hard link is not a symlink to the guest
        }
        if raw[..n].ends_with(MOUNT_MARK) && may_be_mount_point(g.bytes()) {
            return Err(err(EINVAL)); // a mount point is a directory
        }
        if g.bytes() == b"/proc/self/ns/mnt"
            && IN_DEFAULT_NS.load(Ordering::Relaxed)
            && has_two_ns()
        {
            const DEFAULT_NS: &[u8] = b"mnt:[4026531841]";
            out[..DEFAULT_NS.len()].copy_from_slice(DEFAULT_NS);
            n = DEFAULT_NS.len();
        } else if is_init_mount_ns(g.bytes()) {
            // Everything runs in the app's mount namespace. Android 9's vold
            // refuses AppFuse to a process that shares init's.
            const ROOT_NS: &[u8] = b"mnt:[4026531840]";
            out[..ROOT_NS.len()].copy_from_slice(ROOT_NS);
            n = ROOT_NS.len();
        } else if raw[0] == b'/' {
            // Absolute stored targets are host paths (SP3 section 5).
            n = path::to_guest(st(), &raw[..n], &mut out).map_err(err)?;
            if matches!(proc_entry(g.bytes()), Some((_, rest)) if rest.starts_with(b"fd/")) {
                n = shared_storage_name(&mut out, n);
            }
        } else {
            out[..n].copy_from_slice(&raw[..n]);
        }
    }
    let n = n.min(size);
    // SAFETY: the guest supplied buf with at least `size` bytes.
    unsafe { core::ptr::copy_nonoverlapping(out.as_ptr(), buf, n) };
    Ok(n as isize)
}

/// Gives an open file below `/data/media/<user>` its name in the shared
/// storage, `/storage/emulated/<user>`, where that is the same file. The
/// two are one directory behind a mount link ([`mount`]), and the kernel
/// names a file by its real place. `realpath` asks for this name (Android 10
/// and later), and MediaProvider indexes only files it finds below
/// `/storage`. `name[..n]` is a guest path; returns its new length.
fn shared_storage_name(name: &mut [u8; PATH_MAX + 1], n: usize) -> usize {
    const PRIVATE: &[u8] = b"/data/media/";
    const SHARED: &[u8] = b"/storage/emulated/";
    let Some(rest) = name[..n].strip_prefix(PRIVATE) else {
        return n;
    };
    let len = SHARED.len() + rest.len();
    if !rest.first().is_some_and(u8::is_ascii_digit) || len > PATH_MAX {
        return n;
    }
    let mut new = [0u8; PATH_MAX + 1];
    new[..SHARED.len()].copy_from_slice(SHARED);
    new[SHARED.len()..len].copy_from_slice(rest);
    name[n] = 0;
    let (mut a, mut b, mut g) = (HostPath::new(), HostPath::new(), GuestPath::new());
    // SAFETY: both names end in NUL.
    let found = unsafe {
        xlate(AT_FDCWD, name.as_ptr(), &mut a, &mut g).is_ok()
            && xlate(AT_FDCWD, new.as_ptr(), &mut b, &mut g).is_ok()
    };
    if !found || !same_file(&a, &b) {
        return n;
    }
    *name = new;
    len
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn chdir(p: *const u8) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(AT_FDCWD, p, &mut hp, &mut g)? };
    // SAFETY: valid host path.
    Ok(unsafe { sys!(nr::CHDIR, hp.ptr()) })
}

/// # Safety
/// `buf` must be writable for `size` bytes.
pub unsafe fn getcwd(buf: *mut u8, size: usize) -> R {
    let mut g = [0u8; PATH_MAX + 1];
    let n = fd_guest_path(AT_FDCWD, &mut g[..PATH_MAX]).map_err(|_| err(ENOENT))?;
    // A program that went to /storage/emulated/0/x must not hear of
    // /data/media: a game compared the two and did not find its files.
    let n = shared_storage_name(&mut g, n);
    if n + 1 > size {
        return Err(err(ERANGE));
    }
    // SAFETY: the guest supplied buf with at least `size` bytes; g[n] is 0.
    unsafe { core::ptr::copy_nonoverlapping(g.as_ptr(), buf, n + 1) };
    Ok(n as isize + 1)
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn mkdirat(dirfd: i32, p: *const u8, mode: u32) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    let m = new_meta(mode);
    // SAFETY: valid host path.
    let r = unsafe {
        sys!(
            nr::MKDIRAT,
            AT_FDCWD,
            hp.ptr(),
            nb_abi::real_mode(m.mode, true)
        )
    };
    if r == 0 {
        meta_set(&Target::Path(&hp, true), &m);
    }
    if r == -(EEXIST as isize) && is_unpacked_apex(g.bytes(), &hp) {
        return Ok(0);
    }
    Ok(r)
}

/// True for `/apex/<name>` when it holds an APEX module that `nb.py rootfs
/// fetch` unpacked there (it has an `apex_manifest.pb`). Android 13's apexd
/// activates flattened modules by creating that directory and binding the
/// module onto it, and skips a module whose `mkdir` fails, so it listed
/// none (card E11). Such a directory counts as a new, empty mount point:
/// its `mkdir` succeeds, and the bind onto it is a no-op ([`mount`]).
fn is_unpacked_apex(guest: &[u8], hp: &HostPath) -> bool {
    let Some(name) = guest.strip_prefix(b"/apex/") else {
        return false;
    };
    const MANIFEST: &[u8] = b"/apex_manifest.pb\0";
    if name.is_empty() || name.contains(&b'/') || hp.len + MANIFEST.len() > HP_CAP {
        return false;
    }
    let mut p = HostPath::new();
    p.buf[..hp.len].copy_from_slice(hp.bytes());
    p.buf[hp.len..hp.len + MANIFEST.len()].copy_from_slice(MANIFEST);
    p.len = hp.len + MANIFEST.len() - 1;
    // SAFETY: valid NUL-terminated host path.
    unsafe { sys!(nr::FACCESSAT, AT_FDCWD, p.ptr(), 0usize) == 0 }
}

/// Makes `hp` a symlink to the host file bound at the guest's `/dev/kmsg`.
/// None when there is no such binding.
fn kmsg_node(hp: &HostPath) -> Option<isize> {
    let st = st();
    for i in 0..(st.n_bindings as usize).min(st.bindings.len()) {
        if st.bindings[i].guest.as_bytes() != b"/dev/kmsg" {
            continue;
        }
        let host = st.bindings[i].host.as_bytes();
        let mut target = [0u8; 256];
        if host.len() >= target.len() {
            return None;
        }
        target[..host.len()].copy_from_slice(host);
        // SAFETY: valid NUL-terminated paths.
        return Some(unsafe { sys!(nr::SYMLINKAT, target.as_ptr(), AT_FDCWD, hp.ptr()) });
    }
    None
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn mknodat(dirfd: i32, p: *const u8, mode: u32, dev: u32) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    let mut m = new_meta(mode);
    let ty = mode & S_IFMT;
    // Nodes for devices the host serves directly become symlinks to them.
    // The doubled slash marks the link as a device node for `lstat`.
    if ty == S_IFCHR {
        let host_node: Option<&[u8]> = match (dev >> 8 & 0xfff, dev & 0xff) {
            (1, 3) => Some(b"//dev/null\0"),
            (1, 5) => Some(b"//dev/zero\0"),
            (1, 7) => Some(b"//dev/full\0"),
            (1, 8) => Some(b"//dev/random\0"),
            (1, 9) => Some(b"//dev/urandom\0"),
            (5, 0) => Some(b"//dev/tty\0"),
            (5, 2) => Some(b"//dev/ptmx\0"),
            _ => None,
        };
        if let Some(node) = host_node {
            // SAFETY: valid NUL-terminated paths.
            return Ok(unsafe { sys!(nr::SYMLINKAT, node.as_ptr(), AT_FDCWD, hp.ptr()) });
        }
        // The kernel log. Android 4.4's init makes its own node for it
        // (/dev/__kmsg__) instead of opening /dev/kmsg; link the node to
        // the file the guest's /dev/kmsg is bound to.
        if (dev >> 8 & 0xfff, dev & 0xff) == (1, 11) {
            if let Some(r) = kmsg_node(&hp) {
                return Ok(r);
            }
        }
    }
    // Other device nodes become empty placeholder files (SP4 section 6).
    let real_ty = match ty {
        S_IFCHR => {
            m.kind = META_KIND_CHR;
            m.rdev = dev;
            S_IFREG
        }
        S_IFBLK => {
            m.kind = META_KIND_BLK;
            m.rdev = dev;
            S_IFREG
        }
        0 => S_IFREG,
        S_IFREG | S_IFIFO | S_IFSOCK => ty,
        _ => return Err(err(EINVAL)),
    };
    let rmode = real_ty | nb_abi::real_mode(m.mode, false) as u32;
    // SAFETY: valid host path.
    let r = unsafe { sys!(nr::MKNODAT, AT_FDCWD, hp.ptr(), rmode, 0) };
    if r == 0 {
        meta_set(&Target::Path(&hp, true), &m);
    }
    Ok(r)
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn unlinkat(dirfd: i32, p: *const u8, flags: u32) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    let mut store = HostPath::new();
    let linked = flags & AT_REMOVEDIR == 0 && link_store(&hp, &mut store);
    if flags & AT_REMOVEDIR != 0 {
        crate::cgroup::before_rmdir(g.bytes(), hp.bytes())?;
    }
    // SAFETY: valid host path.
    let r = unsafe { sys!(nr::UNLINKAT, AT_FDCWD, hp.ptr(), flags) };
    if r == 0 && linked {
        store_unref(&store);
    }
    Ok(r)
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn renameat2(od: i32, op: *const u8, nd: i32, np: *const u8, flags: u32) -> R {
    let (mut h1, mut h2, mut g) = (HostPath::new(), HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe {
        xlate(od, op, &mut h1, &mut g)?;
        xlate(nd, np, &mut h2, &mut g)?;
        // On the SD card, "a" to "A": the new name is the file's own.
        if path::on_card(g.bytes()) && h1.bytes() == h2.bytes() {
            xlate_abs(g.bytes(), &mut h2)?;
        }
        // A hard-link name that gets overwritten loses one reference.
        let mut store = HostPath::new();
        let replaced = flags == 0 && link_store(&h2, &mut store);
        let r = if flags == 0 {
            sys!(nr::RENAMEAT, AT_FDCWD, h1.ptr(), AT_FDCWD, h2.ptr())
        } else {
            sys!(nr::RENAMEAT2, AT_FDCWD, h1.ptr(), AT_FDCWD, h2.ptr(), flags)
        };
        if r == 0 && replaced {
            store_unref(&store);
        }
        Ok(r)
    }
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn symlinkat(target: *const u8, dirfd: i32, p: *const u8) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    let t = unsafe { guest_str(target)? };
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    if t.first() == Some(&b'/') {
        // Absolute targets are stored as host paths (SP3 section 5).
        let (mut ht, mut gt) = (HostPath::new(), GuestPath::new());
        let n = path::normalize(t, &mut gt.buf).map_err(err)?;
        xlate_abs(&gt.buf[..n.len], &mut ht)?;
        // SAFETY: valid host paths.
        let r = unsafe { sys!(nr::SYMLINKAT, ht.ptr(), AT_FDCWD, hp.ptr()) };
        // Android 11's zygote isolates the data of every child zygote (the
        // WebView's): it mounts a tmpfs over /data/user, which here changes
        // nothing, and links /data/user/0 to /data/data again, which then
        // exists. The link it wants is the one there: report it made
        // (card E11). Anywhere else EEXIST stands (lock files rely on it).
        if r == -(EEXIST as isize)
            && g.bytes() == b"/data/user/0"
            && &gt.buf[..n.len] == b"/data/data"
        {
            let mut link = [0u8; 4096];
            // SAFETY: valid host path and buffer.
            let len = unsafe {
                sys!(
                    nr::READLINKAT,
                    AT_FDCWD,
                    hp.ptr(),
                    link.as_mut_ptr(),
                    link.len()
                )
            };
            let plain = |p: &[u8]| -> usize {
                if p.ends_with(b"/.") {
                    p.len() - 2
                } else {
                    p.len()
                }
            };
            if len > 0 {
                let (l, h) = (&link[..len as usize], ht.bytes());
                if l[..plain(l)] == h[..plain(h)] {
                    return Ok(0);
                }
            }
        }
        Ok(r)
    } else {
        // SAFETY: target is a valid guest string; host path is valid.
        Ok(unsafe { sys!(nr::SYMLINKAT, target, AT_FDCWD, hp.ptr()) })
    }
}

fn load_or_default_meta(t: &Target, real_mode_bits: u32) -> Meta {
    meta_get(t).unwrap_or(Meta {
        mode: (real_mode_bits & 0o7777) as u16,
        ..Meta::default()
    })
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn fchmodat(dirfd: i32, p: *const u8, mode: u32) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    let real = real_stat_mode(&hp, false)?;
    let t = Target::Path(&hp, false);
    let mut m = load_or_default_meta(&t, real);
    m.mode = (mode & 0o7777) as u16;
    meta_set(&t, &m);
    let rmode = nb_abi::real_mode(m.mode, real & S_IFMT == S_IFDIR);
    // SAFETY: valid host path.
    Ok(unsafe { sys!(nr::FCHMODAT, AT_FDCWD, hp.ptr(), rmode) })
}

/// # Safety
/// None beyond a valid fd; kept `unsafe` for uniformity with the other handlers.
pub unsafe fn fchmod(fd: i32, mode: u32) -> R {
    let mut sb = [0u64; 32];
    // SAFETY: valid buffer.
    let r = unsafe { sys!(NR_FSTAT, fd, sb.as_mut_ptr()) };
    if r < 0 {
        return Err(r);
    }
    let real = (sb[2] & 0xffff_ffff) as u32; // st_mode at offset 16
    let t = Target::Fd(fd);
    let mut m = load_or_default_meta(&t, real);
    m.mode = (mode & 0o7777) as u16;
    meta_set(&t, &m);
    let rmode = nb_abi::real_mode(m.mode, real & S_IFMT == S_IFDIR);
    // SAFETY: plain fd call.
    Ok(unsafe { sys!(nr::FCHMOD, fd, rmode) })
}

fn chown_target(t: &Target, real: u32, uid: u32, gid: u32) -> isize {
    if real & S_IFMT == S_IFLNK {
        return 0; // symlinks carry no metadata (SP4 section 2)
    }
    let mut m = load_or_default_meta(t, real);
    if uid != u32::MAX {
        m.uid = uid;
    }
    if gid != u32::MAX {
        m.gid = gid;
    }
    let r = meta_set(t, &m);
    // Objects that cannot hold xattrs (sockets, /proc files): pretend success.
    if r < 0 { 0 } else { r }
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn fchownat(dirfd: i32, p: *const u8, uid: u32, gid: u32, flags: u32) -> R {
    // SAFETY: p is checked for NULL before the read.
    if p.is_null() || (flags & AT_EMPTY_PATH != 0 && unsafe { *p } == 0) {
        // SAFETY: forwarded.
        return unsafe { fchown(dirfd, uid, gid) };
    }
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };
    let nofollow = flags & AT_SYMLINK_NOFOLLOW != 0;
    let real = real_stat_mode(&hp, nofollow)?;
    Ok(chown_target(&Target::Path(&hp, nofollow), real, uid, gid))
}

/// # Safety
/// None beyond a valid fd; kept `unsafe` for uniformity with the other handlers.
pub unsafe fn fchown(fd: i32, uid: u32, gid: u32) -> R {
    let mut sb = [0u64; 32];
    // SAFETY: valid buffer.
    let r = unsafe { sys!(NR_FSTAT, fd, sb.as_mut_ptr()) };
    if r < 0 {
        return Err(r);
    }
    Ok(chown_target(
        &Target::Fd(fd),
        (sb[2] & 0xffff_ffff) as u32,
        uid,
        gid,
    ))
}

/// Handles any syscall whose only translation need is one path argument:
/// the path at `args[idx]` is replaced by its host path and, if `dirfd_idx`
/// is given, that argument is set to `AT_FDCWD`.
///
/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn pass_path(n: u32, a: &[usize; 6], idx: usize, dirfd_idx: Option<usize>) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    let dirfd = dirfd_idx.map_or(AT_FDCWD, |i| a[i] as i32);
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, a[idx] as *const u8, &mut hp, &mut g)? };
    let mut b = *a;
    b[idx] = hp.ptr() as usize;
    if let Some(i) = dirfd_idx {
        b[i] = AT_FDCWD as usize;
    }
    // SAFETY: arguments other than the path are the guest's own.
    Ok(unsafe { raw(n as usize, &b) })
}

/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn utimensat(a: &[usize; 6]) -> R {
    if a[1] == 0 {
        // futimens(): operate on the fd.
        // SAFETY: forwarded unchanged.
        return Ok(unsafe { raw(nr::UTIMENSAT as usize, a) });
    }
    // SAFETY: forwarded.
    unsafe { pass_path(nr::UTIMENSAT, a, 1, Some(0)) }
}

// ---------------------------------------------------------------------------
// Extended attributes (SP4 section 7)
// ---------------------------------------------------------------------------

const XATTR_PREFIX: &[u8] = b"user.nb.";
/// Label reported for files that were never labelled (rootfs files).
const DEFAULT_LABEL: &[u8] = b"u:object_r:system_file:s0\0";

/// Maps a guest attribute name to the name stored on the host.
/// `security.*` and `trusted.*` cannot be set by an app, so they live under
/// `user.nb.`. The shim's own attribute is hidden.
///
/// # Safety
/// `name` must be NULL or a readable NUL-terminated string.
unsafe fn xattr_name(name: *const u8, out: &mut [u8; 300]) -> Result<*const u8, isize> {
    if name.is_null() {
        return Err(err(EFAULT));
    }
    // SAFETY: bounded scan of pages found readable (card H4).
    let n = match unsafe { guest_strnlen(name, 256) } {
        Ok(n) => n,
        Err(StrErr::Fault) => return Err(err(EFAULT)),
        Err(StrErr::TooLong) => return Err(err(ERANGE)),
    };
    // SAFETY: n bytes were just read.
    let s = unsafe { core::slice::from_raw_parts(name, n) };
    if s == META_XATTR.to_bytes() || s.starts_with(XATTR_PREFIX) {
        return Err(err(ENODATA));
    }
    if s.starts_with(b"security.") || s.starts_with(b"trusted.") {
        out[..XATTR_PREFIX.len()].copy_from_slice(XATTR_PREFIX);
        out[XATTR_PREFIX.len()..XATTR_PREFIX.len() + n].copy_from_slice(s);
        out[XATTR_PREFIX.len() + n] = 0;
        return Ok(out.as_ptr());
    }
    Ok(name)
}

/// The eight get/set/remove xattr syscalls. `path_based` selects whether
/// `a[0]` is a path (translated) or an fd. `a[1]` is always the name.
///
/// # Safety
/// Guest pointers must be valid per the syscall's contract.
pub unsafe fn xattr(n: u32, a: &[usize; 6], path_based: bool, is_get: bool) -> R {
    let mut name = [0u8; 300];
    let mut b = *a;
    // SAFETY: forwarded.
    b[1] = unsafe { xattr_name(a[1] as *const u8, &mut name)? } as usize;
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    if path_based {
        // SAFETY: forwarded.
        unsafe { xlate(AT_FDCWD, a[0] as *const u8, &mut hp, &mut g)? };
        b[0] = hp.ptr() as usize;
    }
    // SAFETY: arguments other than path and name are the guest's own.
    let r = unsafe { raw(n as usize, &b) };
    // The kernel keeps no user attributes on a symlink, where the label is
    // stored: labelling one (Android 11's zygote relabels /data/user/0, a
    // mount point here, card E11) succeeds and changes nothing.
    // SAFETY: a[1] was validated by xattr_name.
    if n == nr::LSETXATTR
        && r == err(EPERM)
        && unsafe { cstr_eq(a[1] as *const u8, b"security.selinux") }
    {
        return Ok(0);
    }
    // Unlabelled files report a default SELinux label instead of ENODATA.
    // SAFETY: a[1] was validated by xattr_name; value buffer per contract.
    unsafe {
        if is_get && r == err(ENODATA) && cstr_eq(a[1] as *const u8, b"security.selinux") {
            let (buf, size) = (a[2] as *mut u8, a[3]);
            if size == 0 {
                return Ok(DEFAULT_LABEL.len() as isize);
            }
            if size < DEFAULT_LABEL.len() {
                return Err(err(ERANGE));
            }
            core::ptr::copy_nonoverlapping(DEFAULT_LABEL.as_ptr(), buf, DEFAULT_LABEL.len());
            return Ok(DEFAULT_LABEL.len() as isize);
        }
    }
    Ok(r)
}

/// # Safety
/// `p` must be a readable NUL-terminated string.
unsafe fn cstr_eq(p: *const u8, s: &[u8]) -> bool {
    // SAFETY: caller contract; stops at the first mismatch or terminator.
    unsafe {
        for (i, &c) in s.iter().enumerate() {
            if *p.add(i) != c {
                return false;
            }
        }
        *p.add(s.len()) == 0
    }
}

// ---------------------------------------------------------------------------
// Directory mounts (syscalls.md section 16).
//
// A bind mount or an sdcardfs mount of one guest directory on another is
// stored as a symlink at the mount point whose target is the source's host
// path followed by "/.". The kernel then resolves paths through it for
// every guest process, with no shared mount table. The "/." marks the link
// as a mount point: `stat` reports it as a directory on a device of its
// own, and `umount` turns it back into an empty directory.
// ---------------------------------------------------------------------------

const MS_REMOUNT: usize = 0x20;
const MS_BIND: usize = 0x1000;
const MOUNT_MARK: &[u8] = b"/.";
/// XORed into `st_dev` of a mount point so that it differs from its parent.
const MOUNT_DEV_FLIP: u64 = 0x00a5_0000;

/// True if the host path is a symlink that stands for a mount point.
fn is_mount_link(hp: &HostPath) -> bool {
    let mut link = [0u8; PATH_MAX + 1];
    // SAFETY: valid path and buffer.
    let n = unsafe {
        sys!(
            nr::READLINKAT,
            AT_FDCWD,
            hp.ptr(),
            link.as_mut_ptr(),
            link.len()
        )
    };
    n > MOUNT_MARK.len() as isize && link[..n as usize].ends_with(MOUNT_MARK)
}

/// Guest paths under which mount points are looked for by `stat`. Keeps the
/// extra `readlink` away from every other `stat`.
fn may_be_mount_point(guest: &[u8]) -> bool {
    guest.starts_with(b"/mnt/")
        || guest.starts_with(b"/storage")
        || path::apex_module_len(guest).is_some()
        || (guest == USER_0 && apexd())
}

/// `/data/data` is mounted here. Android 14's vold looks at this path itself
/// before it unlocks the user, and when it finds no directory the user's data
/// is wiped; older versions look at `/data/data`.
const USER_0: &[u8] = b"/data/user/0";

/// True if the guest's apexd mounts its modules itself (Android 14).
fn apexd() -> bool {
    st().profile & nb_abi::PROFILE_APEXD != 0
}

/// True if both host paths lead to the same file.
fn same_file(a: &HostPath, b: &HostPath) -> bool {
    let (mut sa, mut sb) = ([0u64; 32], [0u64; 32]);
    // SAFETY: valid paths; the buffers are larger than any struct stat.
    unsafe {
        sys!(NR_FSTATAT, AT_FDCWD, a.ptr(), sa.as_mut_ptr(), 0usize) == 0
            && sys!(NR_FSTATAT, AT_FDCWD, b.ptr(), sb.as_mut_ptr(), 0usize) == 0
            && sa == sb
    }
}

/// Moves a directory that a mount hides out of the way, to the first free
/// `<dir>.nb-hidden-<n>`.
fn cover(dst: &HostPath) -> bool {
    const TAG: &[u8] = b".nb-hidden-";
    if dst.len + TAG.len() + 3 >= HP_CAP {
        return false;
    }
    let mut to = HostPath::new();
    to.buf[..dst.len].copy_from_slice(dst.bytes());
    to.buf[dst.len..dst.len + TAG.len()].copy_from_slice(TAG);
    to.len = dst.len + TAG.len() + 2;
    for n in 0..100u8 {
        to.buf[to.len - 2] = b'0' + n / 10;
        to.buf[to.len - 1] = b'0' + n % 10;
        // An empty directory of that name is replaced, a full one is not.
        // SAFETY: valid host paths.
        if unsafe { sys!(nr::RENAMEAT, AT_FDCWD, dst.ptr(), AT_FDCWD, to.ptr()) } == 0 {
            return true;
        }
    }
    false
}

/// Where vold mounts AppFuse (`StorageManager.openProxyFileDescriptor`).
const APPFUSE: &[u8] = b"/mnt/appfuse/";

/// Opens `<mount>/<file>` of AppFuse: the supervisor makes the file.
fn open_appfuse(file: &[u8], flags: u32) -> isize {
    let mut name = [0u8; 128];
    let mut n = 0;
    let mut digits = [0u8; 10];
    let (mut at, mut v) = (digits.len(), flags);
    loop {
        at -= 1;
        digits[at] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for part in [b"pipe:nestbox:appfuse:", file, b":", &digits[at..], b"\0"] {
        name[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    crate::gfpipe::descriptor_from(flags, &name[..n])
}

/// Tells the supervisor which mount a `/dev/fuse` descriptor serves: `opts`
/// are the mount's options, `fd=<n>,…`.
fn name_appfuse(mount: &[u8], opts: &[u8]) {
    let Some(rest) = opts.strip_prefix(b"fd=") else {
        return;
    };
    let fd = rest
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .fold(0usize, |n, c| n.wrapping_mul(10) + (c - b'0') as usize);
    const TAG: &[u8] = b"NBMOUNT:";
    let mut msg = [0u8; 64];
    let n = TAG.len() + mount.len();
    if n <= msg.len() {
        msg[..TAG.len()].copy_from_slice(TAG);
        msg[TAG.len()..n].copy_from_slice(mount);
        // SAFETY: valid buffer.
        unsafe { sys!(nr::WRITE, fd, msg.as_ptr(), n) };
    }
}

/// `mount`. Everything except directory binds, sdcardfs and the emulated
/// storage's FUSE is accepted and ignored (SP2 section 6).
///
/// # Safety
/// `a` holds the guest's `mount` arguments.
pub unsafe fn mount(a: &[usize; 6]) -> R {
    let flags = a[3];
    // SAFETY: a NULL type is allowed; otherwise a guest string.
    let (sdcardfs, fuse) = if a[2] == 0 {
        (false, false)
    } else {
        let kind = unsafe { guest_str(a[2] as *const u8)? };
        (kind == b"sdcardfs", kind == b"fuse")
    };
    if apexd() && a[0] != 0 && flags & (MS_REMOUNT | MS_BIND) == 0 {
        // SAFETY: a guest string.
        let dev = unsafe { guest_str(a[0] as *const u8)? };
        if path::is_loop_device(dev) {
            // SAFETY: forwarded.
            return unsafe { mount_module(a[1] as *const u8) };
        }
    }
    if flags & MS_REMOUNT != 0 || !(sdcardfs || fuse || flags & MS_BIND != 0) || a[0] == 0 {
        return Ok(0);
    }
    let (mut src, mut dst, mut g) = (HostPath::new(), HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe {
        xlate(AT_FDCWD, a[1] as *const u8, &mut dst, &mut g)?;
    }
    if apexd() && !fuse && !sdcardfs {
        // SAFETY: a guest string.
        let from = unsafe { guest_str(a[0] as *const u8)? };
        // SAFETY: `from` is a NUL-terminated guest string.
        if unsafe { bind_apexd(from, &dst, g.bytes()) } {
            return Ok(0);
        }
    }
    let emulated = g.bytes().starts_with(b"/mnt/") && g.bytes().ends_with(b"/emulated");
    let from = if fuse {
        // Android 11 and later: vold mounts /mnt/user/<user>/emulated, which
        // MediaProvider serves from /data/media. The guest gets that
        // directory itself; MediaProvider's session stays idle
        // (nb-supervisor's gfpipe.rs).
        if let Some(mount) = g.bytes().strip_prefix(APPFUSE)
            && a[4] != 0
        {
            // SAFETY: the options, a guest string.
            name_appfuse(mount, unsafe { guest_str(a[4] as *const u8)? });
        }
        if !(emulated && g.bytes().starts_with(b"/mnt/user/")) {
            return Ok(0);
        }
        c"/data/media".as_ptr()
    } else {
        a[0] as *const u8
    };
    // SAFETY: a guest string or our own.
    unsafe { xlate(AT_FDCWD, from, &mut src, &mut g)? };
    // A bind of a directory onto itself: vold puts Android/data and
    // Android/obb of /data/media over the same ones of the FUSE mount.
    if is_mount_link(&dst) || src.len + MOUNT_MARK.len() >= HP_CAP || same_file(&src, &dst) {
        return Ok(0);
    }
    // init makes the user's directory in it before the mount.
    if emulated && dst.len + 2 < HP_CAP {
        let mut user = HostPath::new();
        user.buf[..dst.len].copy_from_slice(dst.bytes());
        user.buf[dst.len..dst.len + 2].copy_from_slice(b"/0");
        user.len = dst.len + 2;
        // SAFETY: valid host path; fails if it is missing or not empty.
        unsafe { sys!(nr::UNLINKAT, AT_FDCWD, user.ptr(), AT_REMOVEDIR) };
    }
    // Only an empty directory can become a mount point here; a bind onto
    // anything else stays a no-op. The emulated storage must not: vold
    // removes its mount point while MediaProvider is restarted, and apps
    // then make /storage/emulated/0 and folders in it, which on a phone only
    // root could. The mount would hide them, so they are moved aside (nb-run
    // empties /mnt at every boot).
    // SAFETY: valid host path.
    if unsafe { sys!(nr::UNLINKAT, AT_FDCWD, dst.ptr(), AT_REMOVEDIR) } != 0
        && !(emulated && cover(&dst))
    {
        return Ok(0);
    }
    link_mount(&src, &dst);
    Ok(0)
}

/// Makes `dst`, whose directory was just removed, a mount point of the
/// directory `src`; an empty directory again if that fails. `src` must leave
/// room for the mark.
fn link_mount(src: &HostPath, dst: &HostPath) -> bool {
    let mut target = HostPath::new();
    target.buf[..src.len].copy_from_slice(src.bytes());
    target.buf[src.len..src.len + MOUNT_MARK.len()].copy_from_slice(MOUNT_MARK);
    target.len = src.len + MOUNT_MARK.len();
    // SAFETY: valid host paths.
    unsafe {
        let linked = sys!(nr::SYMLINKAT, target.ptr(), AT_FDCWD, dst.ptr()) == 0;
        if !linked {
            sys!(nr::MKDIRAT, AT_FDCWD, dst.ptr(), 0o755usize);
        }
        linked
    }
}

/// apexd's mount of a loop device on `/apex/<name>@<version>` (Android 14):
/// shows the module unpacked at `/apex/<name>` (`loopdev`). A loop device
/// mounted anywhere else is refused: nothing reads it.
///
/// # Safety
/// `at` must be a readable C string.
unsafe fn mount_module(at: *const u8) -> R {
    let (mut src, mut dst, mut g) = (HostPath::new(), HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(AT_FDCWD, at, &mut dst, &mut g)? };
    let n = path::apex_module_len(g.bytes()).ok_or(err(ENODEV))?;
    xlate_abs(&g.bytes()[..n], &mut src)?;
    if !is_unpacked_apex(&g.bytes()[..n], &src) || src.len + MOUNT_MARK.len() >= HP_CAP {
        return Err(err(ENODEV));
    }
    // SAFETY: valid host path.
    if unsafe { sys!(nr::UNLINKAT, AT_FDCWD, dst.ptr(), AT_REMOVEDIR) } != 0 {
        return Err(err(EBUSY));
    }
    if link_mount(&src, &dst) {
        Ok(0)
    } else {
        Err(err(EIO))
    }
}

/// The binds of Android 14's start that change what a path shows: apexd's
/// list of modules and the linker's configuration, both first for the
/// modules of the bootstrap stage and then for all. Each is a relative link
/// that is pointed elsewhere (nb-run binds `/linkerconfig` to such a link).
///
/// # Safety
/// `from` must be followed by a NUL byte.
unsafe fn bind_apexd(from: &[u8], dst: &HostPath, at: &[u8]) -> bool {
    let dir: &[u8] = match at {
        b"/apex/apex-info-list.xml" => b"/apex/",
        b"/linkerconfig" => b"/linkerconfig/",
        _ => return false,
    };
    let Some(name) = from.strip_prefix(dir) else {
        return false;
    };
    if name.is_empty() || name.contains(&b'/') {
        return false;
    }
    // SAFETY: valid host path; `name` ends at from's NUL byte. A directory
    // at `dst` (an older container) is left alone: UNLINKAT refuses it.
    let linked = unsafe {
        sys!(nr::UNLINKAT, AT_FDCWD, dst.ptr(), 0usize);
        sys!(nr::SYMLINKAT, name.as_ptr(), AT_FDCWD, dst.ptr()) == 0
    };
    if linked && name.starts_with(b".bootstrap-") {
        forget_modules(dst);
    }
    linked
}

/// The bootstrap stage's `/apex/<name>@<version>` are in a mount namespace
/// of their own on a phone. There is one here, and the second apexd must
/// find its mount points free: they are removed when the first is done.
/// `in_apex` is a file in `/apex`.
fn forget_modules(in_apex: &HostPath) {
    const DIR: u32 = O_DIRECTORY | O_CLOEXEC;
    let Some(slash) = in_apex.bytes().iter().rposition(|&c| c == b'/') else {
        return;
    };
    let mut p = HostPath::new();
    p.buf[..slash].copy_from_slice(&in_apex.bytes()[..slash]);
    p.len = slash;
    #[repr(align(8))]
    struct Entries([u8; 2048]);
    let mut e = Entries([0; 2048]);
    // SAFETY: valid path, descriptor and buffer. The names are
    // NUL-terminated in their records.
    unsafe {
        let fd = sys!(nr::OPENAT, AT_FDCWD, p.ptr(), DIR, 0);
        if fd < 0 {
            return;
        }
        loop {
            let n = sys!(nr::GETDENTS64, fd, e.0.as_mut_ptr(), e.0.len());
            if n <= 0 {
                break;
            }
            let data = &e.0[..n as usize];
            let mut at = 0;
            // struct linux_dirent64: ino, off, u16 reclen, u8 type, name.
            while at + 19 < data.len() {
                let len = u16::from_le_bytes([data[at + 16], data[at + 17]]) as usize;
                if len < 20 || at + len > data.len() {
                    break;
                }
                const DT_LNK: u8 = 10;
                let name = &data[at + 19..at + len];
                let end = name.iter().position(|&b| b == 0).unwrap_or(0);
                if data[at + 18] == DT_LNK && name[..end].contains(&b'@') {
                    sys!(nr::UNLINKAT, fd, name.as_ptr(), 0usize);
                }
                at += len;
            }
        }
        sys!(nr::CLOSE, fd);
    }
}

/// `umount2`: a mount point made by [`mount`] becomes an empty directory
/// again. Anything else is accepted and ignored.
///
/// # Safety
/// `a` holds the guest's `umount2` arguments.
pub unsafe fn umount(a: &[usize; 6]) -> R {
    let (mut dst, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(AT_FDCWD, a[0] as *const u8, &mut dst, &mut g)? };
    if is_mount_link(&dst) {
        // SAFETY: valid host path.
        unsafe {
            sys!(nr::UNLINKAT, AT_FDCWD, dst.ptr(), 0usize);
            sys!(nr::MKDIRAT, AT_FDCWD, dst.ptr(), 0o755usize);
        }
    }
    Ok(0)
}

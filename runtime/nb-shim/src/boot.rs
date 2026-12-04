//! Loader entry: restores process state, installs the trap machinery, maps
//! the guest program and its interpreter, and jumps. Spec: address-space.md.

use crate::elf::{self, ET_DYN, Header, PF_R, PF_W, PF_X, PT_INTERP, PT_LOAD, PT_PHDR, Phdr};
use crate::fs::{GuestPath, HostPath, xlate_abs};
use crate::path;
use crate::sys;
use crate::sys::*;
use crate::trap;
use nb_abi::{
    AT_FLAGS_NESTBOX, ENTRY_MAGIC, ENTRY_TABLE_OFFSET, ENTRY_TABLE_SIZE, ENTRY_VERSION, EntryTable,
    PATH_MAX, ProcState, STATE_AREA_SIZE, STATE_MAGIC, STATE_OFFSET, STATE_VERSION, STATS_FILE,
    STATS_OFFSET, STATS_SIZE, ZONE_BASE, nr,
};

const PAGE: usize = 4096;
const HDR_BUF: usize = 4096;

const AT_NULL: usize = 0;
/// The Linux personality type of a 32-bit process (personality(2)).
#[cfg(target_arch = "arm")]
const PER_LINUX32: isize = 0x0008;
const AT_PHDR: usize = 3;
const AT_PHENT: usize = 4;
const AT_PHNUM: usize = 5;
const AT_BASE: usize = 7;
const AT_FLAGS: usize = 8;
const AT_ENTRY: usize = 9;
const AT_UID: usize = 11;
const AT_EUID: usize = 12;
const AT_GID: usize = 13;
const AT_EGID: usize = 14;
const AT_SECURE: usize = 23;
const AT_EXECFN: usize = 31;

#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".globl nb_jump",
    ".type nb_jump,%function",
    "nb_jump:",
    "mov sp, x1",
    "mov x16, x0",
    "mov x0, #0",
    "mov x1, #0",
    "mov x2, #0",
    "mov x3, #0",
    "mov x29, #0",
    "mov x30, #0",
    "br x16",
);

#[cfg(target_arch = "arm")]
core::arch::global_asm!(
    ".syntax unified",
    ".thumb",
    ".globl nb_jump",
    ".type nb_jump,%function",
    ".thumb_func",
    "nb_jump:",
    "mov sp, r1",
    "mov r4, r0",
    "movs r0, #0",
    "movs r1, #0",
    "movs r2, #0",
    "movs r3, #0",
    "mov lr, r0",
    "bx r4",
);

unsafe extern "C" {
    /// Sets the stack pointer, clears the argument registers and jumps to `entry`.
    fn nb_jump(entry: usize, sp: usize) -> !;
}

fn align_down(v: usize) -> usize {
    v & !(PAGE - 1)
}
fn align_up(v: usize) -> usize {
    (v + PAGE - 1) & !(PAGE - 1)
}

struct Loaded {
    bias: usize,
    entry: usize,
    phdr: usize,
    phnum: usize,
    phent: usize,
}

fn prot_of(flags: u32) -> usize {
    (if flags & PF_R != 0 { PROT_READ } else { 0 })
        | (if flags & PF_W != 0 { PROT_WRITE } else { 0 })
        | (if flags & PF_X != 0 { PROT_EXEC } else { 0 })
}

/// Opens a normalised guest path read-only.
fn open_guest(g: &[u8]) -> isize {
    let mut hp = HostPath::new();
    if xlate_abs(g, &mut hp).is_err() {
        return -(nb_abi::errno::ENAMETOOLONG as isize);
    }
    // SAFETY: valid NUL-terminated host path.
    unsafe { sys!(nr::OPENAT, AT_FDCWD, hp.ptr(), O_RDONLY | O_CLOEXEC) }
}

fn read_headers(fd: i32, buf: &mut [u8; HDR_BUF]) -> Header {
    // SAFETY: valid fd and buffer.
    let n = unsafe { pread(fd, buf.as_mut_ptr(), HDR_BUF, 0) };
    if n < 64 {
        die(b"cannot read program header", 126);
    }
    let Ok(h) = elf::parse_header(&buf[..n as usize]) else {
        die(b"not a supported ELF file", 126)
    };
    if h.is64 != cfg!(target_pointer_width = "64") {
        die(b"ELF class does not match this loader", 126);
    }
    if h.phoff as usize + h.phnum as usize * h.phentsize as usize > n as usize {
        die(b"program headers beyond the first page", 126);
    }
    h
}

/// Maps all PT_LOAD segments of an open ELF file (SP1 section 5).
fn map_elf(fd: i32, buf: &[u8; HDR_BUF], h: &Header) -> Loaded {
    let ph = |i: u16| -> Phdr {
        elf::phdr(buf, h, i).unwrap_or_else(|_| die(b"bad program header", 126))
    };

    let (mut lo, mut hi) = (usize::MAX, 0usize);
    for i in 0..h.phnum {
        let p = ph(i);
        if p.ptype == PT_LOAD {
            lo = lo.min(align_down(p.vaddr as usize));
            hi = hi.max(align_up((p.vaddr + p.memsz) as usize));
        }
    }
    if lo >= hi {
        die(b"no loadable segments", 126);
    }

    // Reserve the whole span, then map segments over it.
    let anon = MAP_PRIVATE | MAP_ANONYMOUS;
    // SAFETY: reserving fresh address space.
    let base = unsafe {
        if h.etype == ET_DYN {
            mmap(0, hi - lo, PROT_NONE, anon, -1, 0)
        } else {
            mmap(lo, hi - lo, PROT_NONE, anon | MAP_FIXED_NOREPLACE, -1, 0)
        }
    };
    if is_err(base) || (h.etype != ET_DYN && base as usize != lo) {
        die(b"cannot reserve address space for the program", 126);
    }
    let bias = (base as usize).wrapping_sub(lo);

    let mut phdr_addr = 0usize;
    for i in 0..h.phnum {
        let p = ph(i);
        if p.ptype == PT_PHDR {
            phdr_addr = bias.wrapping_add(p.vaddr as usize);
        }
        if p.ptype != PT_LOAD {
            continue;
        }
        let prot = prot_of(p.flags);
        let seg_start = bias.wrapping_add(p.vaddr as usize);
        let file_end = seg_start + p.filesz as usize;
        let mem_end = seg_start + p.memsz as usize;
        let page_start = align_down(seg_start);
        let file_off = p.offset as usize - (seg_start - page_start);

        // SAFETY: every range lies inside the span reserved above.
        unsafe {
            if p.filesz > 0 {
                let r = mmap(
                    page_start,
                    align_up(file_end) - page_start,
                    prot,
                    MAP_PRIVATE | MAP_FIXED,
                    fd,
                    file_off as u64,
                );
                if is_err(r) {
                    eprint_num(b"mmap of segment failed, errno ", -r as i64);
                    die(b"cannot map program segment", 126);
                }
            }
            if p.memsz > p.filesz {
                // Zero the tail of the last file page, then add anonymous pages.
                let zero_from = file_end;
                let zero_to = align_up(file_end);
                if prot & PROT_WRITE != 0 && zero_to > zero_from && p.filesz > 0 {
                    core::ptr::write_bytes(zero_from as *mut u8, 0, zero_to - zero_from);
                }
                let anon_start = if p.filesz > 0 { zero_to } else { page_start };
                if align_up(mem_end) > anon_start {
                    let r = mmap(
                        anon_start,
                        align_up(mem_end) - anon_start,
                        prot,
                        anon | MAP_FIXED,
                        -1,
                        0,
                    );
                    if is_err(r) {
                        die(b"cannot map bss", 126);
                    }
                }
            }
            if phdr_addr == 0 && p.offset <= h.phoff && h.phoff < p.offset + p.filesz {
                phdr_addr = seg_start + (h.phoff - p.offset) as usize;
            }
        }
    }

    Loaded {
        bias,
        entry: bias.wrapping_add(h.entry as usize),
        phdr: phdr_addr,
        phnum: h.phnum as usize,
        phent: h.phentsize as usize,
    }
}

/// Reads the PT_INTERP path, if any, into `out`.
fn interp_path(fd: i32, buf: &[u8; HDR_BUF], h: &Header, out: &mut [u8; 256]) -> Option<usize> {
    for i in 0..h.phnum {
        let Ok(p) = elf::phdr(buf, h, i) else {
            return None;
        };
        if p.ptype == PT_INTERP {
            let len = (p.filesz as usize).min(out.len());
            // SAFETY: valid fd and buffer. The offset is passed in the form
            // both ABIs accept for small values (see exec.rs).
            let n = unsafe { pread(fd, out.as_mut_ptr(), len, p.offset as usize) };
            if n <= 0 {
                die(b"cannot read interpreter path", 126);
            }
            let n = n as usize;
            return Some(out[..n].iter().position(|&b| b == 0).unwrap_or(n));
        }
    }
    None
}

/// # Safety
/// `buf` must be writable for `len` bytes.
unsafe fn pread(fd: i32, buf: *mut u8, len: usize, off: usize) -> isize {
    // SAFETY: forwarded. arm32 passes the 64-bit offset in r4:r5 after a pad.
    unsafe {
        #[cfg(target_arch = "aarch64")]
        {
            sys!(nr::PREAD64, fd, buf, len, off)
        }
        #[cfg(target_arch = "arm")]
        {
            sys!(nr::PREAD64, fd, buf, len, 0, off, 0)
        }
    }
}

/// Reads the state memfd into the fixed state area (SP1 sections 3 and 4).
fn load_state(fd: i32) {
    let addr = ZONE_BASE + STATE_OFFSET;
    // SAFETY: mapping the reserved, unused state area.
    let r = unsafe {
        mmap(
            addr,
            STATE_AREA_SIZE,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE,
            -1,
            0,
        )
    };
    if r as usize != addr {
        die(b"cannot map the state area", 126);
    }
    let size = core::mem::size_of::<ProcState>();
    // SAFETY: the area was just mapped and is larger than ProcState.
    let n = unsafe { pread(fd, addr as *mut u8, size, 0) };
    // SAFETY: closing the inherited fd.
    unsafe { sys!(nr::CLOSE, fd) };
    if n != size as isize || st().magic != STATE_MAGIC || st().version != STATE_VERSION {
        die(b"missing or invalid process state", 126);
    }
}

/// Maps the entry table (address-space.md section 6), read-only, before the
/// guest runs: patched guest libraries find it through `AT_FLAGS`.
fn map_entry_table() {
    let addr = ZONE_BASE + ENTRY_TABLE_OFFSET;
    // SAFETY: the reserved, unused entry table area of the zone.
    let r = unsafe {
        mmap(
            addr,
            ENTRY_TABLE_SIZE,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE,
            -1,
            0,
        )
    };
    if r as usize != addr {
        die(b"cannot map the entry table", 126);
    }
    // SAFETY: the page was just mapped writable.
    unsafe {
        (addr as *mut EntryTable).write(EntryTable {
            magic: ENTRY_MAGIC,
            version: ENTRY_VERSION,
            count: 1,
            _pad: 0,
            syscall: trap::entry_syscall as *const () as usize,
        });
        sys!(nr::MPROTECT, addr, ENTRY_TABLE_SIZE, PROT_READ);
    }
}

/// Maps the container's shared statistics page (`<sock_dir>/stats`, card
/// R4). Without the file (a container from before it) nothing is counted.
fn map_stats() {
    let dir = st().sock_dir.as_bytes();
    let mut path = [0u8; 300];
    let name = STATS_FILE.as_bytes();
    if dir.len() + 1 + name.len() >= path.len() {
        return;
    }
    path[..dir.len()].copy_from_slice(dir);
    path[dir.len()] = b'/';
    path[dir.len() + 1..dir.len() + 1 + name.len()].copy_from_slice(name);
    // SAFETY: NUL-terminated path; the stats area of the zone is unused.
    unsafe {
        let fd = sys!(nr::OPENAT, AT_FDCWD, path.as_ptr(), O_RDWR | O_CLOEXEC);
        if fd < 0 {
            return;
        }
        let addr = ZONE_BASE + STATS_OFFSET;
        let r = mmap(
            addr,
            STATS_SIZE,
            PROT_READ | PROT_WRITE,
            MAP_SHARED | MAP_FIXED_NOREPLACE,
            fd as i32,
            0,
        );
        sys!(nr::CLOSE, fd);
        if r as usize == addr {
            trap::STATS_MAPPED.store(true, core::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Entry point called from `_start` with the kernel-provided stack pointer.
///
/// # Safety
/// `sp` must be the initial process stack as set up by the kernel for
/// `execve(loader, [loader, "<fd>:<guest path>", argv0, ...], envp)`.
pub unsafe fn loader_main(sp: *mut usize) -> ! {
    // SAFETY: layout of the initial stack: argc, argv[], NULL, envp[], NULL, auxv[].
    unsafe {
        let argc = *sp;
        let argv = sp.add(1) as *const *const u8;
        if argc < 3 {
            die(b"usage: internal; started without a guest program", 126);
        }

        // argv[1] = "<fd>:<guest path>"
        let spec = *argv.add(1);
        let Some(spec_len) = strnlen(spec, PATH_MAX + 32) else {
            die(b"bad program spec", 126)
        };
        let spec_bytes = core::slice::from_raw_parts(spec, spec_len);
        let Some(colon) = spec_bytes.iter().position(|&b| b == b':') else {
            die(b"bad program spec", 126)
        };
        let mut fd = 0i32;
        for &c in &spec_bytes[..colon] {
            if !c.is_ascii_digit() {
                die(b"bad program spec", 126);
            }
            fd = fd * 10 + (c - b'0') as i32;
        }
        let exe_ptr = spec.add(colon + 1);
        let exe_given = &spec_bytes[colon + 1..];

        load_state(fd);
        sys!(nr::UMASK, 0); // SP4 section 3: the guest's umask is emulated
        // The exec that started us raised the stack limit to get Android
        // 4.4's memory layout (PROFILE_LEGACY_MMAP); the layout stays.
        #[cfg(target_arch = "arm")]
        if st().profile & nb_abi::PROFILE_LEGACY_MMAP != 0 {
            sys::set_stack_soft(nb_abi::LEGACY_STACK_LIMIT);
        }

        map_entry_table();
        map_stats();
        trap::init_pool();
        if trap::install_handler() < 0 {
            die(b"cannot install the SIGSYS handler", 126);
        }
        trap::install_fault_reporter();
        if st().filter_installed == 0 {
            let r = trap::install_filter();
            if r < 0 {
                eprint_num(b"seccomp errno ", -r as i64);
                die(b"cannot install the seccomp filter", 126);
            }
            (*st_mut()).filter_installed = 1;
        }

        // A 32-bit guest runs as PER_LINUX32, as 32-bit bionic sets from
        // Android 5 on (4.4's does not): the kernel then shows it the 32-bit
        // /proc/cpuinfo ("Features: ... vfp ... neon ..."), not the 64-bit
        // one. FMOD Ex (Where's My Water) refuses to start without it. Under
        // nb-a32 the call is emulated and nb-a32 writes that /proc/cpuinfo.
        // The flags (high bits) are kept.
        #[cfg(target_arch = "arm")]
        {
            let cur = sys!(nr::PERSONALITY, 0xffff_ffffusize);
            if cur >= 0 && cur & 0xff != PER_LINUX32 {
                sys!(
                    nr::PERSONALITY,
                    (cur as usize & !0xff) | PER_LINUX32 as usize
                );
            }
        }

        let mut g = GuestPath::new();
        if exe_given.first() != Some(&b'/') {
            die(b"guest program path is not absolute", 127);
        }
        let Ok(norm) = path::normalize(exe_given, &mut g.buf) else {
            die(b"guest path too long", 127)
        };
        g.len = norm.len;
        (*st_mut()).exe.set(g.bytes());

        // Name the main thread after the guest program, as the kernel would
        // have (it currently carries the loader's name). PR_SET_NAME = 15.
        let base = g.bytes().rsplit(|&b| b == b'/').next().unwrap_or(b"");
        let mut comm = [0u8; 16];
        let n = base.len().min(15);
        comm[..n].copy_from_slice(&base[..n]);
        sys!(nr::PRCTL, 15, comm.as_ptr());

        let exe_fd = open_guest(g.bytes());
        if exe_fd < 0 {
            eprint(g.bytes());
            die(b": cannot open guest program", 127);
        }
        let mut buf = [0u8; HDR_BUF];
        let h = read_headers(exe_fd as i32, &mut buf);
        let prog = map_elf(exe_fd as i32, &buf, &h);

        let mut ipath = [0u8; 256];
        let mut entry = prog.entry;
        let mut interp_base = 0usize;
        if let Some(n) = interp_path(exe_fd as i32, &buf, &h, &mut ipath) {
            let mut gi = GuestPath::new();
            let Ok(norm) = path::normalize(&ipath[..n], &mut gi.buf) else {
                die(b"bad interpreter path", 127)
            };
            let ifd = open_guest(&gi.buf[..norm.len]);
            if ifd < 0 {
                eprint(&ipath[..n]);
                die(b": cannot open program interpreter", 127);
            }
            let mut ibuf = [0u8; HDR_BUF];
            let ih = read_headers(ifd as i32, &mut ibuf);
            let interp = map_elf(ifd as i32, &ibuf, &ih);
            sys!(nr::CLOSE, ifd);
            entry = interp.entry;
            interp_base = interp.bias;
        }
        sys!(nr::CLOSE, exe_fd);

        // Drop argv[0] (loader) and argv[1] (spec) in place: the new stack
        // starts two words higher, which keeps the ABI's stack alignment.
        let new_sp = sp.add(2);
        *new_sp = argc - 2;

        // Find and patch the auxiliary vector (SP1 section 6).
        let mut p = new_sp.add(1 + (argc - 2) + 1); // past argv and its NULL
        while *p != 0 {
            p = p.add(1); // envp
        }
        let mut aux = p.add(1);
        let c = &st().creds;
        while *aux != AT_NULL {
            let val = aux.add(1);
            match *aux {
                AT_PHDR => *val = prog.phdr,
                AT_PHENT => *val = prog.phent,
                AT_PHNUM => *val = prog.phnum,
                AT_BASE => *val = interp_base,
                AT_ENTRY => *val = prog.entry,
                AT_FLAGS => *val = AT_FLAGS_NESTBOX,
                AT_UID => *val = c.ruid as usize,
                AT_EUID => *val = c.euid as usize,
                AT_GID => *val = c.rgid as usize,
                AT_EGID => *val = c.egid as usize,
                AT_SECURE => *val = 0,
                AT_EXECFN => *val = exe_ptr as usize,
                _ => {}
            }
            aux = aux.add(2);
        }

        nb_jump(entry, new_sp as usize)
    }
}

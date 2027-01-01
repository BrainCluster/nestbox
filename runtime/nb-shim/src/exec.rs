//! `execve` through the loader. Spec: syscalls.md section 5, address-space.md
//! sections 3 and 7.

use crate::elf;
use crate::fs::{GuestPath, HostPath, R, xlate, xlate_abs};
use crate::path;
use crate::sys;
use crate::sys::*;
use nb_abi::errno::*;
use nb_abi::{PATH_MAX, ProcState, nr};

const HDR: usize = 256;
const MAX_SCRIPT_DEPTH: usize = 4;

fn err(e: i32) -> isize {
    -(e as isize)
}

/// Reads the first bytes of a host file.
///
/// Also replaces `g` with the file's canonical guest path (symlinks
/// resolved), which is what `/proc/self/exe` must report.
fn read_head(hp: &HostPath, buf: &mut [u8; HDR], g: &mut GuestPath) -> Result<usize, isize> {
    // SAFETY: valid NUL-terminated path and buffers.
    unsafe {
        let fd = sys!(nr::OPENAT, AT_FDCWD, hp.ptr(), O_RDONLY | O_CLOEXEC);
        if fd < 0 {
            return Err(fd);
        }
        let n = sys!(nr::READ, fd, buf.as_mut_ptr(), HDR);

        let mut link = [0u8; 40];
        let mut d = [0u8; 20];
        let digits = fmt_dec(fd as u64, &mut d);
        let prefix = b"/proc/self/fd/";
        link[..prefix.len()].copy_from_slice(prefix);
        link[prefix.len()..prefix.len() + digits.len()].copy_from_slice(digits);
        let mut host = [0u8; PATH_MAX + 1];
        let hn = sys!(
            nr::READLINKAT,
            AT_FDCWD,
            link.as_ptr(),
            host.as_mut_ptr(),
            host.len()
        );
        sys!(nr::CLOSE, fd);
        if hn > 0 {
            let host = &host[..hn as usize];
            // Keep the given name for files outside the guest namespace
            // (for example an emulated hard link's store file).
            let root = st().root.as_bytes();
            if host.starts_with(root)
                && host.get(root.len()) == Some(&b'/')
                && let Ok(len) = path::to_guest(st(), host, &mut g.buf)
            {
                g.len = len;
            }
        }
        if n < 0 { Err(n) } else { Ok(n as usize) }
    }
}

/// Splits a `#!` line into interpreter and optional single argument.
fn parse_shebang(head: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    let line = head.strip_prefix(b"#!")?;
    let line = &line[..line.iter().position(|&b| b == b'\n').unwrap_or(line.len())];
    fn trim(s: &[u8]) -> &[u8] {
        let a = s
            .iter()
            .position(|b| !b" \t\r".contains(b))
            .unwrap_or(s.len());
        let z = s
            .iter()
            .rposition(|b| !b" \t\r".contains(b))
            .map_or(a, |i| i + 1);
        &s[a..z]
    }
    let line = trim(line);
    if line.is_empty() {
        return None;
    }
    match line.iter().position(|b| b" \t".contains(b)) {
        Some(i) => {
            let arg = trim(&line[i..]);
            Some((&line[..i], if arg.is_empty() { None } else { Some(arg) }))
        }
        None => Some((line, None)),
    }
}

/// Bump allocator over one anonymous mapping, used to build the new argv.
struct Arena {
    base: usize,
    len: usize,
    used: usize,
}

impl Arena {
    fn new(len: usize) -> Result<Self, isize> {
        let len = (len + 4095) & !4095;
        // SAFETY: fresh anonymous mapping.
        let p = unsafe {
            mmap(
                0,
                len,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        if is_err(p) {
            Err(p)
        } else {
            Ok(Self {
                base: p as usize,
                len,
                used: 0,
            })
        }
    }
    fn alloc(&mut self, n: usize) -> *mut u8 {
        let n = (n + 15) & !15;
        debug_assert!(self.used + n <= self.len);
        let p = (self.base + self.used) as *mut u8;
        self.used += n;
        p
    }
    fn cstr(&mut self, parts: &[&[u8]]) -> *const u8 {
        let n: usize = parts.iter().map(|p| p.len()).sum();
        let dst = self.alloc(n + 1);
        let mut o = 0;
        for p in parts {
            // SAFETY: dst has n + 1 bytes.
            unsafe { core::ptr::copy_nonoverlapping(p.as_ptr(), dst.add(o), p.len()) };
            o += p.len();
        }
        // SAFETY: within the allocation.
        unsafe { *dst.add(n) = 0 };
        dst
    }
    fn free(self) {
        // SAFETY: unmapping our own mapping.
        unsafe { sys!(nr::MUNMAP, self.base, self.len) };
    }
}

/// Creates the state memfd for a new program image (SP1 sections 3 and 4).
/// The live state is not modified, because a `vfork` child shares it with
/// its parent.
fn state_memfd(exe: &[u8], creds: &nb_abi::Creds) -> Result<i32, isize> {
    // SAFETY: plain syscalls on our own memory.
    unsafe {
        let fd = sys!(nr::MEMFD_CREATE, c"nb-state".as_ptr(), 0);
        if fd < 0 {
            return Err(fd);
        }
        let size = core::mem::size_of::<ProcState>();
        let w = sys!(nr::WRITE, fd, st() as *const ProcState, size);
        if w != size as isize {
            sys!(nr::CLOSE, fd);
            return Err(err(EIO));
        }
        // Patch the `exe` field in the copy.
        let off = core::mem::offset_of!(ProcState, exe);
        let mut field = st().exe;
        field.set(exe);
        let p = &field as *const _ as *const u8;
        let w = sys!(
            nr::PWRITE64,
            fd,
            p,
            core::mem::size_of_val(&field),
            pwrite_off_lo(off),
            off,
            0
        );
        if w < 0 {
            sys!(nr::CLOSE, fd);
            return Err(w);
        }
        // And the credentials, which exec may change.
        let off = core::mem::offset_of!(ProcState, creds);
        let w = sys!(
            nr::PWRITE64,
            fd,
            creds as *const nb_abi::Creds as *const u8,
            core::mem::size_of::<nb_abi::Creds>(),
            pwrite_off_lo(off),
            off,
            0
        );
        if w < 0 {
            sys!(nr::CLOSE, fd);
            return Err(w);
        }
        Ok(fd as i32)
    }
}

// pwrite64 takes a 64-bit offset: one register on arm64, an aligned register
// pair (r4, r5) preceded by a pad (r3) on arm32.
#[cfg(target_arch = "aarch64")]
fn pwrite_off_lo(off: usize) -> usize {
    off
}
#[cfg(target_arch = "arm")]
fn pwrite_off_lo(_off: usize) -> usize {
    0
}

fn firewall_tool(exe: &[u8]) -> Option<&'static [u8]> {
    match exe {
        b"/system/bin/iptables" => Some(b"iptables"),
        b"/system/bin/ip6tables" => Some(b"ip6tables"),
        _ => None,
    }
}

/// The table an `iptables` command line wants to read or change; `None` for
/// one that does neither (help, the version, a mistake).
fn firewall_command(args: &[*const u8]) -> Option<&'static [u8]> {
    const TABLES: [&[u8]; 5] = [b"filter", b"nat", b"mangle", b"raw", b"security"];
    let arg = |i: usize| -> Option<&[u8]> {
        let p = *args.get(i)?;
        if !readable(p, 1) {
            return None;
        }
        let mut n = 0;
        // SAFETY: the page of each byte was found readable.
        while unsafe { *p.add(n) } != 0 {
            n += 1;
            if n > 255 || ((p as usize + n) & 4095 == 0 && !readable(p.wrapping_add(n), 1)) {
                return None;
            }
        }
        // SAFETY: n bytes were just read.
        Some(unsafe { core::slice::from_raw_parts(p, n) })
    };
    let (mut table, mut command): (&'static [u8], bool) = (b"filter", false);
    let mut i = 1;
    while i < args.len() {
        match arg(i)? {
            b"-t" => {
                i += 1;
                let name = arg(i)?;
                table = TABLES.iter().copied().find(|t| *t == name)?;
            }
            b"-w" if !command => return None, // not known to old versions
            [b'-', c, rest @ ..] if b"ADIRLSFZNXPE".contains(c) && rest.is_empty() => {
                command = true
            }
            [b'-', c, ..] if b"hV".contains(c) => return None,
            b"--help" | b"--version" => return None,
            _ => {}
        }
        i += 1;
    }
    command.then_some(table)
}

/// The phone's firewall is closed to an app, so `iptables` always ends the
/// same way (exit code 3). Said here at once: Android 4.4's netd runs it
/// some 270 times at every start, one after the other, which took half of a
/// translated guest's start (arm32-translation.md section 9.11).
fn firewall_refused(tool: &[u8], table: &[u8]) -> ! {
    let mut line = [0u8; 256];
    let mut n = 0;
    for part in [
        tool,
        b": can't initialize ",
        tool,
        b" table `",
        table,
        b"': Permission denied\nPerhaps ",
        tool,
        b" or your kernel needs to be upgraded.\n",
    ] {
        line[n..n + part.len()].copy_from_slice(part);
        n += part.len();
    }
    // SAFETY: plain syscalls; the process ends as the program would.
    unsafe {
        sys!(nr::WRITE, 2, line.as_ptr(), n);
        loop {
            sys!(nr::EXIT_GROUP, 3);
        }
    }
}

/// # Safety
/// `p`, `argv` and `envp` must be valid per the `execve` contract.
pub unsafe fn execve(
    dirfd: i32,
    p: *const u8,
    argv: *const *const u8,
    envp: *const *const u8,
) -> R {
    let (mut hp, mut g) = (HostPath::new(), GuestPath::new());
    // SAFETY: forwarded.
    unsafe { xlate(dirfd, p, &mut hp, &mut g)? };

    // Resolve `#!` chains. `script_args` collects, innermost last, what must be
    // inserted before the original arguments.
    let mut head = [0u8; HDR];
    let mut interp_store = [[0u8; HDR]; MAX_SCRIPT_DEPTH];
    let mut inserted: [(usize, usize, usize); MAX_SCRIPT_DEPTH] = [(0, 0, 0); MAX_SCRIPT_DEPTH];
    let mut depth = 0;
    let mut script_guest = GuestPath::new();
    let is64 = loop {
        let n = read_head(&hp, &mut head, &mut g)?;
        if elf::is_elf(&head[..n]) {
            match elf::parse_header(&head[..n]) {
                Ok(h) => break h.is64,
                Err(_) => return Err(err(ENOEXEC)),
            }
        }
        let Some((interp, arg)) = parse_shebang(&head[..n]) else {
            return Err(err(ENOEXEC));
        };
        if depth == MAX_SCRIPT_DEPTH {
            return Err(err(ELOOP));
        }
        if interp.first() != Some(&b'/') {
            return Err(err(ENOENT));
        }
        // Remember "interp [arg]" and the script's own guest path for argv.
        let store = &mut interp_store[depth];
        store[..interp.len()].copy_from_slice(interp);
        let arg_len = arg.map_or(0, |a| {
            store[interp.len()..interp.len() + a.len()].copy_from_slice(a);
            a.len()
        });
        inserted[depth] = (interp.len(), arg_len, 0);
        if depth == 0 {
            script_guest.buf[..g.len].copy_from_slice(g.bytes());
            script_guest.len = g.len;
        }
        depth += 1;
        let norm = path::normalize(interp, &mut g.buf).map_err(err)?;
        g.len = norm.len;
        xlate_abs(g.bytes(), &mut hp)?;
    };

    let s = st();
    let loader = if is64 {
        s.loader64.as_bytes()
    } else {
        s.loader32.as_bytes()
    };
    if loader.is_empty() {
        return Err(err(ENOEXEC));
    }
    // A 32-bit program on a phone without AArch32 (or with translation
    // forced) runs under nb-a32, the 32-bit loader its first argument
    // (arm32-translation.md section 3.6).
    let via_a32 = !is64 && s.translate32 != 0;
    if via_a32 && s.a32.as_bytes().is_empty() {
        return Err(err(ENOEXEC));
    }

    // Count the original arguments.
    let mut argc = 0usize;
    if !argv.is_null() {
        loop {
            // Each page of the array is checked before it is read (card H4);
            // the strings themselves go to the kernel, which checks them.
            let slot = argv.wrapping_add(argc);
            let w = core::mem::size_of::<usize>();
            if (argc == 0 || (slot as usize) & 4095 < w) && !readable(slot as *const u8, w) {
                return Err(err(EFAULT));
            }
            // SAFETY: the slot's page was found readable.
            if unsafe { (*slot).is_null() } {
                break;
            }
            argc += 1;
        }
    }

    if depth == 0
        && let Some(tool) = firewall_tool(g.bytes())
    {
        // SAFETY: argc arguments were counted above.
        let args = unsafe { core::slice::from_raw_parts(argv, argc) };
        if let Some(table) = firewall_command(args) {
            firewall_refused(tool, table);
        }
    }

    // Set-user-ID and set-group-ID programs (not scripts, as on Linux).
    let creds = match crate::fs::meta_of(&hp) {
        Some(m) if depth == 0 => nb_abi::exec_creds(&s.creds, m.mode, m.uid, m.gid),
        _ => s.creds,
    };
    let fd = state_memfd(g.bytes(), &creds)?;
    let word = core::mem::size_of::<usize>();
    let mut arena = match Arena::new(
        (argc + 3 * depth + 11) * word + 4 * (PATH_MAX + 64) + 64 + depth * 2 * HDR,
    ) {
        Ok(a) => a,
        Err(e) => {
            // SAFETY: closing our own fd.
            unsafe { sys!(nr::CLOSE, fd) };
            return Err(e);
        }
    };

    let mut d = [0u8; 20];
    let loader_c = arena.cstr(&[loader]);
    let spec_c = arena.cstr(&[fmt_dec(fd as u64, &mut d), b":", g.bytes()]);
    let a32_c = if via_a32 {
        arena.cstr(&[s.a32.as_bytes()])
    } else {
        core::ptr::null()
    };
    // From a 64-bit process, nb-a32 gets the container's seccomp program,
    // which the 32-bit loader does not install again (card Y8: the 7.1
    // zygote's unshare reached the kernel). An nb-a32 starting nb-a32
    // passes its own copy.
    #[cfg(not(target_arch = "arm"))]
    let filter_fd = if via_a32 {
        crate::trap::filter_memfd()
    } else {
        -1
    };
    #[cfg(target_arch = "arm")]
    let filter_fd: isize = -1;
    let mut d2 = [0u8; 20];
    let (opt_c, filter_c) = if filter_fd >= 0 {
        (
            arena.cstr(&[b"--filter"]),
            arena.cstr(&[fmt_dec(filter_fd as u64, &mut d2)]),
        )
    } else {
        (core::ptr::null(), core::ptr::null())
    };
    let new_argv = arena.alloc((argc + 2 * depth + 7) * word) as *mut *const u8;
    let mut i = 0;
    let mut put = |v: *const u8| {
        // SAFETY: the array was sized for every entry written below.
        unsafe { *new_argv.add(i) = v };
        i += 1;
    };
    if via_a32 {
        put(a32_c);
        if filter_fd >= 0 {
            put(opt_c);
            put(filter_c);
        }
    }
    put(loader_c);
    put(spec_c);
    if depth == 0 {
        for k in 0..argc {
            // SAFETY: k < argc.
            put(unsafe { *argv.add(k) });
        }
        if argc == 0 {
            put(spec_c); // some argv[0] must exist; never dereferenced as a path
        }
    } else {
        // Kernel rule: argv = [interp, arg?, script path, original argv[1..]],
        // applied from the outermost script inwards.
        for level in (0..depth).rev() {
            let (il, al, _) = inserted[level];
            let store = &interp_store[level];
            put(arena.cstr(&[&store[..il]]));
            if al > 0 {
                put(arena.cstr(&[&store[il..il + al]]));
            }
        }
        put(arena.cstr(&[script_guest.bytes()]));
        for k in 1..argc {
            // SAFETY: k < argc.
            put(unsafe { *argv.add(k) });
        }
    }
    put(core::ptr::null());

    let program = if via_a32 { a32_c } else { loader_c };
    // Android 4.4's memory layout for a 32-bit program
    // (PROFILE_LEGACY_MMAP): an unlimited stack at exec selects it, in the
    // kernel and likewise in nb-a32; the loader restores the limit.
    let legacy = !is64 && s.profile & nb_abi::PROFILE_LEGACY_MMAP != 0;
    let old_stack = if legacy {
        sys::set_stack_soft(u64::MAX)
    } else {
        None
    };
    // SAFETY: program path, argv and envp are valid NUL-terminated arrays.
    let r = unsafe { sys!(nr::EXECVE, program, new_argv, envp) };
    // Only reached on failure.
    if let Some(old) = old_stack {
        sys::set_stack_soft(old);
    }
    // SAFETY: closing our own fds.
    unsafe {
        sys!(nr::CLOSE, fd);
        if filter_fd >= 0 {
            sys!(nr::CLOSE, filter_fd);
        }
    }
    arena.free();
    Err(r)
}

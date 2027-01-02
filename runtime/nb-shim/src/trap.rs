//! seccomp filter installation, the SIGSYS handler and the syscall dispatcher.
//! Spec: docs/specs/syscalls.md.

use crate::bpf::{self, ArchSpec, Cond, SockFilter};
use crate::fs::{self, flat};
use crate::sys::*;
use crate::{ashmem, binder, exec, fbdev, net, sys};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use nb_abi::errno::*;
use nb_abi::{
    AUDIT_ARCH_AARCH64, AUDIT_ARCH_ARM, COUNTER_TRAPS, COUNTER_UNHANDLED, PROFILE_TRACE,
    ZONE_BASE_ARM, ZONE_BASE_ARM64, ZONE_SIZE, nr, nr_arm as a32, nr_arm64 as a64,
};

const PR_SET_SECCOMP: u32 = 22;
const PR_SET_NO_NEW_PRIVS: u32 = 38;
const SECCOMP_MODE_FILTER: usize = 2;

// ---------------------------------------------------------------------------
// Trap sets (SP2). Both ABIs are always installed so a 64-bit process can
// exec a 32-bit guest program.
// ---------------------------------------------------------------------------

const TRAPS_A64: &[u32] = &[
    a64::OPENAT,
    a64::OPENAT2,
    a64::NEWFSTATAT,
    a64::FSTAT,
    a64::STATX,
    a64::FACCESSAT,
    a64::FACCESSAT2,
    a64::READLINKAT,
    a64::CHDIR,
    a64::GETCWD,
    a64::MKDIRAT,
    a64::MKNODAT,
    a64::UNLINKAT,
    a64::RENAMEAT,
    a64::RENAMEAT2,
    a64::SYMLINKAT,
    a64::LINKAT,
    a64::FCHMODAT,
    a64::FCHMOD,
    a64::FCHOWNAT,
    a64::FCHOWN,
    a64::UTIMENSAT,
    a64::TRUNCATE,
    a64::STATFS,
    a64::SETXATTR,
    a64::LSETXATTR,
    a64::GETXATTR,
    a64::LGETXATTR,
    a64::LISTXATTR,
    a64::LLISTXATTR,
    a64::REMOVEXATTR,
    a64::LREMOVEXATTR,
    a64::INOTIFY_ADD_WATCH,
    a64::EXECVE,
    a64::EXECVEAT,
    a64::CHROOT,
    a64::UMASK,
    a64::GETUID,
    a64::GETEUID,
    a64::GETGID,
    a64::GETEGID,
    a64::GETRESUID,
    a64::GETRESGID,
    a64::GETGROUPS,
    a64::SETUID,
    a64::SETGID,
    a64::SETREUID,
    a64::SETREGID,
    a64::SETRESUID,
    a64::SETRESGID,
    a64::SETFSUID,
    a64::SETFSGID,
    a64::SETGROUPS,
    a64::SCHED_SETSCHEDULER,
    a64::SCHED_SETATTR,
    a64::RT_SIGACTION,
    a64::RT_SIGPROCMASK,
    a64::SIGALTSTACK,
    a64::SECCOMP,
    a64::BRK,
    a64::MOUNT,
    a64::UMOUNT2,
    a64::PIVOT_ROOT,
    a64::UNAME,
    a64::SETHOSTNAME,
    a64::SETDOMAINNAME,
    a64::SWAPON,
    a64::SWAPOFF,
    a64::INIT_MODULE,
    a64::ACCT,
    a64::KILL,
    a64::SETTIMEOFDAY,
    a64::SYSLOG,
    a64::UNSHARE,
    a64::SETNS,
    a64::REBOOT,
    a64::CAPGET,
    a64::CAPSET,
    a64::FSETXATTR,
    a64::FGETXATTR,
    a64::FREMOVEXATTR,
    a64::BIND,
    a64::CLOSE,
    a64::CONNECT,
    a64::GETSOCKNAME,
    a64::GETPEERNAME,
    a64::BPF,
];

const TRAPS_A32: &[u32] = &[
    a32::OPEN,
    a32::OPENAT,
    a32::OPENAT2,
    a32::STAT64,
    a32::LSTAT64,
    a32::FSTAT64,
    a32::FSTATAT64,
    a32::STATX,
    a32::ACCESS,
    a32::FACCESSAT,
    a32::FACCESSAT2,
    a32::READLINK,
    a32::READLINKAT,
    a32::CHDIR,
    a32::GETCWD,
    a32::MKDIR,
    a32::MKDIRAT,
    a32::MKNOD,
    a32::MKNODAT,
    a32::UNLINK,
    a32::RMDIR,
    a32::UNLINKAT,
    a32::RENAME,
    a32::RENAMEAT,
    a32::RENAMEAT2,
    a32::SYMLINK,
    a32::SYMLINKAT,
    a32::LINK,
    a32::LINKAT,
    a32::CHMOD,
    a32::FCHMODAT,
    a32::FCHMOD,
    a32::CHOWN32,
    a32::LCHOWN32,
    a32::FCHOWNAT,
    a32::FCHOWN32,
    a32::UTIMENSAT,
    // Android 4.4's bionic calls the old utimes (installing an app's native
    // libraries); handled below as utimensat.
    a32::UTIMES,
    a32::TRUNCATE,
    a32::TRUNCATE64,
    a32::STATFS,
    a32::STATFS64,
    a32::SETXATTR,
    a32::LSETXATTR,
    a32::GETXATTR,
    a32::LGETXATTR,
    a32::LISTXATTR,
    a32::LLISTXATTR,
    a32::REMOVEXATTR,
    a32::LREMOVEXATTR,
    a32::INOTIFY_ADD_WATCH,
    a32::EXECVE,
    a32::EXECVEAT,
    a32::CHROOT,
    a32::UMASK,
    a32::GETUID32,
    a32::GETEUID32,
    a32::GETGID32,
    a32::GETEGID32,
    a32::GETRESUID32,
    a32::GETRESGID32,
    a32::GETGROUPS32,
    a32::SETUID32,
    a32::SETGID32,
    a32::SETREUID32,
    a32::SETREGID32,
    a32::SETRESUID32,
    a32::SETRESGID32,
    a32::SETFSUID32,
    a32::SETFSGID32,
    a32::SETGROUPS32,
    a32::SCHED_SETSCHEDULER,
    a32::SCHED_SETATTR,
    a32::RT_SIGACTION,
    // 32-bit bionic's sigaction() uses the old call (its sigset_t is too
    // small for rt_sigaction); it must not replace the SIGSYS handler either.
    a32::SIGACTION,
    a32::RT_SIGPROCMASK,
    a32::SIGALTSTACK,
    a32::SECCOMP,
    a32::BRK,
    a32::MOUNT,
    a32::UMOUNT2,
    a32::PIVOT_ROOT,
    a32::UNAME,
    a32::SETHOSTNAME,
    a32::SETDOMAINNAME,
    a32::SWAPON,
    a32::SWAPOFF,
    a32::INIT_MODULE,
    a32::ACCT,
    a32::KILL,
    a32::SETTIMEOFDAY,
    a32::SYSLOG,
    a32::UNSHARE,
    a32::SETNS,
    a32::REBOOT,
    a32::CAPGET,
    a32::CAPSET,
    a32::FSETXATTR,
    a32::FGETXATTR,
    a32::FREMOVEXATTR,
    a32::BIND,
    a32::CLOSE,
    a32::GETSOCKNAME,
    a32::GETPEERNAME,
    a32::CONNECT,
    // Android 4.4's vfork (card E4): run as fork, see vfork_as_fork.
    a32::VFORK,
];

// PR_CAPBSET_DROP needs CAP_SETPCAP; zygote drops the bounding set before
// every fork. Capabilities are emulated (SP4), so accept it.
const PR_CAPBSET_DROP: u32 = 24;
// Android 8 and later: init keeps a service's capabilities across setuid
// with secure bits and passes them on as ambient capabilities, and treats a
// failure as fatal in the child. Capabilities are emulated, so accept both.
const PR_SET_SECUREBITS: u32 = 28;
const PR_CAP_AMBIENT: u32 = 47;
// A process that is not dumpable cannot be read by the supervisor, which
// finds the processes of a container by reading their state area: Android
// 9's logd made itself so and outlived every stop of its guest (card E9).
// Accepted and ignored; the guest's processes are the app's own anyway.
const PR_SET_DUMPABLE: u32 = 4;
const PRCTL_TRAPPED: &[u32] = &[
    PR_SET_DUMPABLE,
    PR_SET_SECCOMP,
    PR_SET_NO_NEW_PRIVS,
    PR_CAPBSET_DROP,
    PR_SET_SECUREBITS,
    PR_CAP_AMBIENT,
];
// AF_KEY, AF_NETLINK, AF_PACKET, AF_VSOCK (sorted).
const SOCKET_NETLINK: &[u32] = &[15, 16, 17, 40];
const SO_PEERCRED: &[u32] = &[17];
// SO_SNDBUFFORCE, SO_RCVBUFFORCE: need CAP_NET_ADMIN.
const SO_BUFFORCE: &[u32] = &[32, 33];
// CLOCK_REALTIME_ALARM, CLOCK_BOOTTIME_ALARM: need CAP_WAKE_ALARM. The guest
// gets the plain clock instead; its timers then do not wake a sleeping phone.
const ALARM_CLOCKS: &[u32] = &[8, 9];
// mmap with exactly PROT_READ: how a process maps its binder receive buffer.
const MMAP_READ_ONLY: &[u32] = &[1];
// mmap with exactly MAP_PRIVATE: how older Chromium tests a shared memory
// region for being read-only (`ashmem::refuses_map`).
const MMAP_PRIVATE_FILE: &[u32] = &[2];
const CLONE_VM: usize = 0x100;
const CLONE_VFORK: usize = 0x4000;
#[cfg(target_arch = "arm")]
const SIGCHLD_NR: usize = 17;

/// `epoll_ctl`'s EPOLL_CTL_ADD.
const EPOLL_CTL_ADD: &[u32] = &[1];

const CONDS_A64: &[Cond] = &[
    Cond::ArgIn {
        nr: a64::PRCTL,
        arg: 0,
        values: PRCTL_TRAPPED,
    },
    // Adding a descriptor: the shim's /proc files (`fs::epoll_add`).
    Cond::ArgIn {
        nr: a64::EPOLL_CTL,
        arg: 1,
        values: EPOLL_CTL_ADD,
    },
    // Setting a limit (Android 9's init raises RLIMIT_RTPRIO for services):
    // see `set_limit`.
    Cond::ArgNonZero {
        nr: a64::PRLIMIT64,
        arg: 2,
    },
    Cond::ArgNonZero {
        nr: a64::SETRLIMIT,
        arg: 1,
    },
    Cond::ArgNonZero {
        nr: a64::EPOLL_PWAIT,
        arg: 4,
    },
    Cond::ArgNonZero {
        nr: a64::PPOLL,
        arg: 3,
    },
    Cond::ArgNonZero {
        nr: a64::PSELECT6,
        arg: 5,
    },
    Cond::ArgNonZero {
        nr: a64::SENDTO,
        arg: 4,
    },
    Cond::ArgIn {
        nr: a64::SOCKET,
        arg: 0,
        values: SOCKET_NETLINK,
    },
    Cond::ArgIn {
        nr: a64::GETSOCKOPT,
        arg: 2,
        values: SO_PEERCRED,
    },
    Cond::ArgIn {
        nr: a64::SETSOCKOPT,
        arg: 2,
        values: SO_BUFFORCE,
    },
    Cond::ArgIn {
        nr: a64::IOCTL,
        arg: 1,
        values: nb_abi::bipc::BINDER_IOCTLS,
    },
    Cond::ArgIn {
        nr: a64::IOCTL,
        arg: 1,
        values: ashmem::IOCTLS,
    },
    Cond::ArgIn {
        nr: a64::IOCTL,
        arg: 1,
        values: crate::gfas::IOCTLS,
    },
    Cond::ArgIn {
        nr: a64::IOCTL,
        arg: 1,
        values: crate::ion::IOCTLS,
    },
    // Android 14's apexd (card E11), which is always 64-bit here.
    Cond::ArgIn {
        nr: a64::IOCTL,
        arg: 1,
        values: crate::loopdev::IOCTLS,
    },
    Cond::ArgIn {
        nr: a64::IOCTL,
        arg: 1,
        values: fbdev::IOCTLS,
    },
    Cond::ArgIn {
        nr: a64::IOCTL,
        arg: 1,
        values: crate::dev::LOGGER_IOCTLS,
    },
    // The interface getters (network.md section 10).
    Cond::ArgIn {
        nr: a64::IOCTL,
        arg: 1,
        values: net::IFREQ_IOCTLS,
    },
    // Every ioctl of type 'E' (evdev): sizes and numbers vary too much to list.
    Cond::ArgMaskEq {
        nr: a64::IOCTL,
        arg: 1,
        mask: 0xff00,
        value: 0x4500,
    },
    // vfork (bionic: clone with CLONE_VFORK, no new stack): see vfork_as_fork.
    Cond::ArgMaskEq {
        nr: a64::CLONE,
        arg: 0,
        mask: CLONE_VFORK as u32,
        value: CLONE_VFORK as u32,
    },
    // Making memory executable: execmod fallback (syscalls.md section 9).
    Cond::ArgMaskEq {
        nr: a64::MPROTECT,
        arg: 2,
        mask: 4,
        value: 4,
    },
    Cond::ArgIn {
        nr: a64::MMAP2,
        arg: 2,
        values: MMAP_READ_ONLY,
    },
    Cond::ArgIn {
        nr: a64::MMAP2,
        arg: 3,
        values: MMAP_PRIVATE_FILE,
    },
    Cond::ArgIn {
        nr: a64::TIMERFD_CREATE,
        arg: 0,
        values: ALARM_CLOCKS,
    },
    Cond::ArgIn {
        nr: a64::TIMER_CREATE,
        arg: 0,
        values: ALARM_CLOCKS,
    },
];

const CONDS_A32: &[Cond] = &[
    Cond::ArgIn {
        nr: a32::PRCTL,
        arg: 0,
        values: PRCTL_TRAPPED,
    },
    Cond::ArgIn {
        nr: a32::EPOLL_CTL,
        arg: 1,
        values: EPOLL_CTL_ADD,
    },
    Cond::ArgNonZero {
        nr: a32::PRLIMIT64,
        arg: 2,
    },
    Cond::ArgNonZero {
        nr: a32::SETRLIMIT,
        arg: 1,
    },
    Cond::ArgNonZero {
        nr: a32::EPOLL_PWAIT,
        arg: 4,
    },
    Cond::ArgNonZero {
        nr: a32::PPOLL,
        arg: 3,
    },
    Cond::ArgNonZero {
        nr: a32::PSELECT6,
        arg: 5,
    },
    Cond::ArgNonZero {
        nr: a32::SENDTO,
        arg: 4,
    },
    Cond::ArgIn {
        nr: a32::SOCKET,
        arg: 0,
        values: SOCKET_NETLINK,
    },
    Cond::ArgIn {
        nr: a32::GETSOCKOPT,
        arg: 2,
        values: SO_PEERCRED,
    },
    Cond::ArgIn {
        nr: a32::SETSOCKOPT,
        arg: 2,
        values: SO_BUFFORCE,
    },
    Cond::ArgIn {
        nr: a32::IOCTL,
        arg: 1,
        values: nb_abi::bipc::BINDER_IOCTLS,
    },
    Cond::ArgIn {
        nr: a32::IOCTL,
        arg: 1,
        values: ashmem::IOCTLS,
    },
    Cond::ArgIn {
        nr: a32::IOCTL,
        arg: 1,
        values: crate::gfas::IOCTLS,
    },
    Cond::ArgIn {
        nr: a32::IOCTL,
        arg: 1,
        values: crate::ion::IOCTLS,
    },
    Cond::ArgIn {
        nr: a32::IOCTL,
        arg: 1,
        values: fbdev::IOCTLS,
    },
    // Android 4.4's logger (card E4).
    Cond::ArgIn {
        nr: a32::IOCTL,
        arg: 1,
        values: crate::dev::LOGGER_IOCTLS,
    },
    // The interface getters (network.md section 10).
    Cond::ArgIn {
        nr: a32::IOCTL,
        arg: 1,
        values: net::IFREQ_IOCTLS,
    },
    // Every ioctl of type 'E' (evdev): sizes and numbers vary too much to list.
    Cond::ArgMaskEq {
        nr: a32::IOCTL,
        arg: 1,
        mask: 0xff00,
        value: 0x4500,
    },
    Cond::ArgMaskEq {
        nr: a32::CLONE,
        arg: 0,
        mask: CLONE_VFORK as u32,
        value: CLONE_VFORK as u32,
    },
    Cond::ArgMaskEq {
        nr: a32::MPROTECT,
        arg: 2,
        mask: 4,
        value: 4,
    },
    Cond::ArgIn {
        nr: a32::MMAP2,
        arg: 2,
        values: MMAP_READ_ONLY,
    },
    // Mapping code: VFP short vectors (`short_vectors`).
    Cond::ArgMaskEq {
        nr: a32::MMAP2,
        arg: 2,
        mask: 4,
        value: 4,
    },
    Cond::ArgIn {
        nr: a32::MMAP2,
        arg: 3,
        values: MMAP_PRIVATE_FILE,
    },
    Cond::ArgIn {
        nr: a32::TIMERFD_CREATE,
        arg: 0,
        values: ALARM_CLOCKS,
    },
    Cond::ArgIn {
        nr: a32::TIMER_CREATE,
        arg: 0,
        values: ALARM_CLOCKS,
    },
];

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

/// The container's seccomp program (both architectures' rules); its length.
fn build_filter(prog: &mut [SockFilter; 1024]) -> Option<usize> {
    let specs = [
        ArchSpec {
            audit_arch: AUDIT_ARCH_AARCH64,
            zone_base: ZONE_BASE_ARM64,
            zone_size: ZONE_SIZE as u32,
            // nb-a32, which runs 32-bit guests on phones without AArch32
            // (card Y1): its own syscalls are the guest's, already handled.
            extra_zone: Some((nb_abi::ZONE_BASE_A32, nb_abi::ZONE_SIZE_A32 as u32)),
            always: TRAPS_A64,
            conds: CONDS_A64,
        },
        ArchSpec {
            audit_arch: AUDIT_ARCH_ARM,
            zone_base: ZONE_BASE_ARM,
            zone_size: ZONE_SIZE as u32,
            extra_zone: None,
            always: TRAPS_A32,
            conds: CONDS_A32,
        },
    ];
    bpf::build(&specs, prog)
}

/// The container's seccomp program in a memfd (not close-on-exec), for
/// `nb-a32 --filter FD` (card Y8): nb-a32 runs it on each of its guest's
/// syscalls, as the kernel would on a phone with AArch32. A 64-bit process
/// that starts a 32-bit one under nb-a32 hands it over this way; nb-a32
/// itself does when it starts another nb-a32.
#[cfg(not(target_arch = "arm"))]
pub fn filter_memfd() -> isize {
    let mut prog = [SockFilter::default(); 1024];
    let Some(len) = build_filter(&mut prog) else {
        return -(ENOMEM as isize);
    };
    let bytes = len * core::mem::size_of::<SockFilter>();
    // SAFETY: plain syscalls on our own memory.
    unsafe {
        let fd = sys!(nr::MEMFD_CREATE, c"nb-a32-filter".as_ptr(), 0);
        if fd < 0 {
            return fd;
        }
        if sys!(nr::WRITE, fd, prog.as_ptr(), bytes) != bytes as isize {
            sys!(nr::CLOSE, fd);
            return -(EIO as isize);
        }
        fd
    }
}

/// Installs the container's seccomp filter. Called once per container; the
/// filter is inherited through fork and exec.
pub fn install_filter() -> isize {
    let mut prog = [SockFilter::default(); 1024];
    let Some(len) = build_filter(&mut prog) else {
        return -(ENOMEM as isize);
    };
    let fprog = SockFprog {
        len: len as u16,
        filter: prog.as_ptr(),
    };
    // SAFETY: valid program; these prctls only restrict the process.
    unsafe {
        let r = sys!(nr::PRCTL, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        if r < 0 {
            return r;
        }
        sys!(
            nr::PRCTL,
            PR_SET_SECCOMP,
            SECCOMP_MODE_FILTER,
            &fprog as *const SockFprog
        )
    }
}

// ---------------------------------------------------------------------------
// SIGSYS handler
// ---------------------------------------------------------------------------

/// Kernel `struct sigaction` (identical field order on arm and arm64).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KSigaction {
    pub handler: usize,
    pub flags: usize,
    pub restorer: usize,
    pub mask: [usize; 8 / core::mem::size_of::<usize>()],
}

const SA_SIGINFO: usize = 4;
const SA_RESTART: usize = 0x1000_0000;
const SA_NODEFER: usize = 0x4000_0000;
const SYS_SECCOMP: i32 = 1;

// Offset of the general registers (x0.. / r0..) inside `ucontext_t`.
#[cfg(target_arch = "aarch64")]
const UC_REGS: usize = 184;
#[cfg(target_arch = "arm")]
const UC_REGS: usize = 32;
// Index of the syscall-number register.
// Offset of `uc_sigmask` inside `ucontext_t`: the mask the kernel restores
// when the handler returns.
#[cfg(target_arch = "aarch64")]
const UC_SIGMASK: usize = 40;
#[cfg(target_arch = "arm")]
const UC_SIGMASK: usize = 104;
// Offset of `uc_stack` inside `ucontext_t`: the alternate signal stack, which
// the kernel sets again when the handler returns.
const UC_STACK: usize = 2 * size_of::<usize>();
#[cfg(target_arch = "aarch64")]
const REG_NR: usize = 8;
#[cfg(target_arch = "arm")]
const REG_NR: usize = 7;

// ---------------------------------------------------------------------------
// Handler stacks
//
// The guest may be running on a very small stack when it traps (bionic's
// signal stacks are 16 KiB, and two signal frames already use most of that),
// while path translation needs tens of kilobytes. The handler therefore
// switches to a stack from this pool before doing any work.
// ---------------------------------------------------------------------------

const POOL_SLOTS: usize = 64;
const SLOT_SIZE: usize = 256 * 1024;

static POOL_BASE: AtomicUsize = AtomicUsize::new(0);
/// One bit per slot in use. A `fork` taken while another thread is inside the
/// handler leaves that thread's bit set in the child for good; the pool is
/// large enough to tolerate this, and an exhausted pool only means the
/// handler runs on the guest's stack.
static POOL_USED: AtomicU64 = AtomicU64::new(0);

/// Reserves the handler stacks. Pages are only committed when first used.
pub fn init_pool() {
    // SAFETY: fresh anonymous mapping.
    let p = unsafe {
        mmap(
            0,
            POOL_SLOTS * SLOT_SIZE,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE,
            -1,
            0,
        )
    };
    if !is_err(p) {
        POOL_BASE.store(p as usize, Ordering::Relaxed);
    }
}

fn claim_slot() -> Option<usize> {
    if POOL_BASE.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let mut used = POOL_USED.load(Ordering::Relaxed);
    loop {
        let free = (!used).trailing_zeros() as usize;
        if free >= POOL_SLOTS {
            return None;
        }
        match POOL_USED.compare_exchange_weak(
            used,
            used | 1 << free,
            Ordering::Acquire,
            Ordering::Relaxed,
        ) {
            Ok(_) => return Some(free),
            Err(now) => used = now,
        }
    }
}

fn release_slot(i: usize) {
    POOL_USED.fetch_and(!(1 << i), Ordering::Release);
}

static POOL_EMPTY_NOTED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Runs `call` on a stack of the pool or, with none left, on one mapped for
/// it: never on the guest's, which may be too small for path translation.
///
/// # Safety
/// As `run_call`.
unsafe fn run_on_pool(call: &mut Call) {
    // SAFETY: caller contract; the stacks are ours.
    unsafe {
        if let Some(i) = claim_slot() {
            let top = POOL_BASE.load(Ordering::Relaxed) + (i + 1) * SLOT_SIZE;
            nb_on_stack(run_call, call, top);
            release_slot(i);
            return;
        }
        if !POOL_EMPTY_NOTED.swap(true, Ordering::Relaxed) {
            trace_kmsg(
                b"nb: handler stacks all in use; mapping more, pid ",
                sys!(nr::GETPID) as usize,
            );
        }
        let p = mmap(
            0,
            SLOT_SIZE,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE,
            -1,
            0,
        );
        if is_err(p) {
            run_call(call);
            return;
        }
        nb_on_stack(run_call, call, p as usize + SLOT_SIZE);
        sys!(nr::MUNMAP, p, SLOT_SIZE);
    }
}

#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".globl nb_on_stack",
    ".type nb_on_stack,%function",
    "nb_on_stack:", // (f, arg, new_sp)
    "stp x29, x30, [sp, #-32]!",
    "str x19, [sp, #16]",
    "mov x29, sp",
    "mov x19, sp",
    "mov sp, x2",
    "mov x9, x0",
    "mov x0, x1",
    "blr x9",
    "mov sp, x19",
    "ldr x19, [sp, #16]",
    "ldp x29, x30, [sp], #32",
    "ret",
);

#[cfg(target_arch = "arm")]
core::arch::global_asm!(
    ".syntax unified",
    ".thumb",
    ".globl nb_on_stack",
    ".type nb_on_stack,%function",
    ".thumb_func",
    "nb_on_stack:", // (f, arg, new_sp)
    "push {{r4, lr}}",
    "mov r4, sp",
    "mov sp, r2",
    "mov r3, r0",
    "mov r0, r1",
    "blx r3",
    "mov sp, r4",
    "pop {{r4, pc}}",
);

unsafe extern "C" {
    /// Calls `f(arg)` with the stack pointer set to `new_sp` (16-byte aligned).
    fn nb_on_stack(f: unsafe extern "C" fn(*mut Call), arg: *mut Call, new_sp: usize);
}

#[repr(C)]
struct Call {
    n: u32,
    args: [usize; 6],
    uc: *mut u8,
    ret: isize,
}

unsafe extern "C" fn run_call(c: *mut Call) {
    // SAFETY: `c` points to the caller's live `Call`.
    unsafe { (*c).ret = dispatch((*c).n, &(*c).args, (*c).uc) };
}

/// Whether `<sock_dir>/stats` is mapped in this process (the loader sets it).
pub static STATS_MAPPED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

const ABI_INDEX: usize = if cfg!(target_arch = "arm") { 1 } else { 0 };

/// Adds one to the container's statistics (card R4): a trap (`fast` false)
/// or an entry-table call.
fn count(n: usize, fast: bool) {
    if n >= nb_abi::STATS_NR || !STATS_MAPPED.load(Ordering::Relaxed) {
        return;
    }
    let s = (nb_abi::ZONE_BASE + nb_abi::STATS_OFFSET) as *mut nb_abi::Stats;
    // SAFETY: the page is mapped (STATS_MAPPED) and shared; u64 counters are
    // naturally aligned, and every writer uses atomic adds.
    unsafe {
        let slot = if fast {
            &raw mut (*s).fast[ABI_INDEX][n]
        } else {
            &raw mut (*s).traps[ABI_INDEX][n]
        };
        AtomicU64::from_ptr(slot).fetch_add(1, Ordering::Relaxed);
    }
}

/// The entry table's `syscall` (address-space.md section 6): patched guest
/// libraries call it instead of trapping (card R4). Runs the dispatcher on
/// a handler stack from the pool, as a trap does, so a call from a small
/// signal stack does not overflow it.
///
/// # Safety
/// `args` points to six words; pointers among them follow the syscall's
/// contract.
pub unsafe extern "C" fn entry_syscall(n: usize, args: *const [usize; 6]) -> isize {
    count(n, true);
    // SAFETY: caller contract.
    let mut call = Call {
        n: n as u32,
        args: unsafe { *args },
        uc: core::ptr::null_mut(),
        ret: 0,
    };
    // SAFETY: as in on_sigsys.
    unsafe {
        run_on_pool(&mut call);
    }
    call.ret
}

unsafe extern "C" fn on_sigsys(_sig: i32, info: *mut i32, uc: *mut u8) {
    // SAFETY: the kernel passes valid siginfo and ucontext pointers to an
    // SA_SIGINFO handler; register slots are word-aligned.
    unsafe {
        if *info.add(2) != SYS_SECCOMP {
            return; // a stray kill(SIGSYS); ignore
        }
        let regs = uc.add(UC_REGS).cast::<usize>();
        count(*regs.add(REG_NR), false);
        let mut call = Call {
            n: *regs.add(REG_NR) as u32,
            args: [
                *regs,
                *regs.add(1),
                *regs.add(2),
                *regs.add(3),
                *regs.add(4),
                *regs.add(5),
            ],
            uc,
            ret: 0,
        };
        run_on_pool(&mut call);
        *regs = call.ret as usize;
    }
}

// ---------------------------------------------------------------------------
// Fault reports (card E4): with --trace, a crash prints where it happened,
// with the mappings around its pc and lr. The guest's own handlers for these
// signals are not installed then.
// ---------------------------------------------------------------------------

const FAULT_SIGNALS: [usize; 4] = [4, 7, 8, 11]; // SIGILL, SIGBUS, SIGFPE, SIGSEGV
const SA_RESETHAND: usize = 0x8000_0000;
#[cfg(target_arch = "aarch64")]
const SI_ADDR: usize = 16;
#[cfg(target_arch = "arm")]
const SI_ADDR: usize = 12;
/// Indices of lr, sp and pc among the general registers.
#[cfg(target_arch = "aarch64")]
const REG_LR_SP_PC: [usize; 3] = [30, 31, 32];
#[cfg(target_arch = "arm")]
const REG_LR_SP_PC: [usize; 3] = [14, 13, 15];

static mut MAPS: [u8; 128 * 1024] = [0; 128 * 1024];
/// The report, written at the end to stderr and to the guest's kernel log
/// (init sends its stderr to /dev/null).
static mut REPORT: [u8; 16384] = [0; 16384];
static REPORT_LEN: AtomicUsize = AtomicUsize::new(0);

fn out(b: &[u8]) {
    let n = REPORT_LEN.load(Ordering::Relaxed);
    // SAFETY: only the dying thread writes the report.
    let r = unsafe { &mut *core::ptr::addr_of_mut!(REPORT) };
    let k = b.len().min(r.len() - n);
    r[n..n + k].copy_from_slice(&b[..k]);
    REPORT_LEN.store(n + k, Ordering::Relaxed);
}

fn hex(v: usize) {
    let digits = core::mem::size_of::<usize>() * 2;
    let mut b = [0u8; 18];
    b[0] = b'0';
    b[1] = b'x';
    for i in 0..digits {
        let d = (v >> ((digits - 1 - i) * 4)) & 0xf;
        b[2 + i] = if d < 10 {
            b'0' + d as u8
        } else {
            b'a' + d as u8 - 10
        };
    }
    out(&b[..2 + digits]);
}

fn dec(v: usize) {
    let mut b = [0u8; 20];
    out(sys::fmt_dec(v as u64, &mut b));
}

#[repr(C)]
struct Iov {
    base: usize,
    len: usize,
}

fn sp_iov(base: usize, len: usize) -> Iov {
    Iov { base, len }
}

fn parse_hex(b: &[u8]) -> usize {
    b.iter().fold(0usize, |v, &c| {
        let d = match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            _ => 0,
        };
        v.wrapping_shl(4) | d as usize
    })
}

/// Appends the report to the host file the guest's `/dev/kmsg` is bound to.
fn report_to_kmsg(report: &[u8]) {
    let st = st();
    for i in 0..(st.n_bindings as usize).min(st.bindings.len()) {
        if st.bindings[i].guest.as_bytes() != b"/dev/kmsg" {
            continue;
        }
        let host = st.bindings[i].host.as_bytes();
        let mut path = [0u8; 256];
        if host.len() >= path.len() {
            return;
        }
        path[..host.len()].copy_from_slice(host);
        const O_WRONLY_APPEND: usize = 0o2001;
        // SAFETY: valid NUL-terminated path and buffer.
        unsafe {
            let fd = sys!(nr::OPENAT, AT_FDCWD, path.as_ptr(), O_WRONLY_APPEND, 0);
            if fd >= 0 {
                sys!(nr::WRITE, fd, report.as_ptr(), report.len());
                sys!(nr::CLOSE, fd);
            }
        }
        return;
    }
}

extern "C" fn on_fault(sig: i32, info: *const u8, uc: *const u8) {
    // SAFETY: the kernel passed a siginfo and a ucontext.
    let (addr, lr, sp, pc) = unsafe {
        let regs = uc.add(UC_REGS) as *const usize;
        #[cfg(target_arch = "aarch64")]
        let r = |i: usize| regs.add(i).read_unaligned();
        #[cfg(target_arch = "arm")]
        let r = |i: usize| (regs as *const u32).add(i).read_unaligned() as usize;
        (
            (info.add(SI_ADDR) as *const usize).read_unaligned(),
            r(REG_LR_SP_PC[0]),
            r(REG_LR_SP_PC[1]),
            r(REG_LR_SP_PC[2]),
        )
    };
    // SAFETY: no preconditions.
    let pid = unsafe { sys!(nr::GETPID) } as usize;
    out(b"nb: fault: pid ");
    dec(pid);
    out(b" signal ");
    dec(sig as usize);
    for (name, v) in [
        (&b"  addr "[..], addr),
        (b"  pc ", pc),
        (b"  lr ", lr),
        (b"  sp ", sp),
    ] {
        out(name);
        hex(v);
    }
    out(b"\n");
    // The mappings that hold pc, lr and the address.
    // SAFETY: plain syscalls; MAPS is only used here, on the way to dying.
    unsafe {
        let fd = sys!(nr::OPENAT, AT_FDCWD, c"/proc/self/maps".as_ptr(), 0, 0);
        if fd >= 0 {
            let buf = &mut *core::ptr::addr_of_mut!(MAPS);
            let mut n = 0;
            while n < buf.len() {
                let r = sys!(nr::READ, fd, buf.as_mut_ptr().add(n), buf.len() - n);
                if r <= 0 {
                    break;
                }
                n += r as usize;
            }
            sys!(nr::CLOSE, fd);
            for line in buf[..n].split(|&c| c == b'\n') {
                let Some(dash) = line.iter().position(|&c| c == b'-') else {
                    continue;
                };
                let end = line[dash + 1..]
                    .iter()
                    .position(|&c| c == b' ')
                    .map_or(line.len(), |e| dash + 1 + e);
                let (lo, hi) = (parse_hex(&line[..dash]), parse_hex(&line[dash + 1..end]));
                if (lo..hi).contains(&pc) || (lo..hi).contains(&lr) || (lo..hi).contains(&addr) {
                    out(b"nb:   ");
                    out(line);
                    out(b"\n");
                }
            }
            // A crude backtrace: the words on the stack that point into
            // executable mappings, as file and offset. Read with
            // process_vm_readv, which fails instead of faulting.
            const WORDS: usize = 2048;
            let mut stack = [0usize; WORDS];
            let local = [sp_iov(
                stack.as_mut_ptr() as usize,
                WORDS * core::mem::size_of::<usize>(),
            )];
            let remote = [sp_iov(sp, WORDS * core::mem::size_of::<usize>())];
            let got = sys!(
                nr::PROCESS_VM_READV,
                pid,
                local.as_ptr(),
                1,
                remote.as_ptr(),
                1,
                0
            );
            let words = if got > 0 {
                got as usize / core::mem::size_of::<usize>()
            } else {
                0
            };
            let mut shown = 0;
            for (k, &w) in stack[..words].iter().enumerate() {
                if shown >= 48 {
                    break;
                }
                for line in buf[..n].split(|&c| c == b'\n') {
                    let Some(dash) = line.iter().position(|&c| c == b'-') else {
                        continue;
                    };
                    let end = line[dash + 1..]
                        .iter()
                        .position(|&c| c == b' ')
                        .map_or(line.len(), |e| dash + 1 + e);
                    let (lo, hi) = (parse_hex(&line[..dash]), parse_hex(&line[dash + 1..end]));
                    if !(lo..hi).contains(&w) || line.get(end + 3) != Some(&b'x') {
                        continue;
                    }
                    // "lo-hi perms offset dev inode   path"
                    let fields: [&[u8]; 6] = {
                        let mut f: [&[u8]; 6] = [&[]; 6];
                        let mut i = 0;
                        for part in line.split(|&c| c == b' ').filter(|p| !p.is_empty()) {
                            if i < 6 {
                                f[i] = part;
                                i += 1;
                            }
                        }
                        f
                    };
                    let file_off = parse_hex(fields[2]);
                    out(b"nb:   sp+");
                    dec(k * core::mem::size_of::<usize>());
                    out(b" ");
                    hex(w - lo + file_off);
                    out(b" ");
                    let path = fields[5];
                    let tail = path.rsplit(|&c| c == b'/').next().unwrap_or(path);
                    out(tail);
                    out(b"\n");
                    shown += 1;
                    break;
                }
            }
        }
    }
    let n = REPORT_LEN.load(Ordering::Relaxed);
    // SAFETY: the report is complete.
    let report: &[u8] = unsafe { &(&*core::ptr::addr_of!(REPORT))[..n] };
    sys::eprint(report);
    report_to_kmsg(report);
    // SA_RESETHAND: returning faults again, now with the default action.
}

/// A trace line for the guest's kernel log too: init's stderr is /dev/null.
fn trace_kmsg(msg: &[u8], n: usize) {
    let mut line = [0u8; 128];
    let mut d = [0u8; 20];
    let num = sys::fmt_dec(n as u64, &mut d);
    let (m, k) = (msg.len().min(100), num.len());
    line[..m].copy_from_slice(&msg[..m]);
    line[m..m + k].copy_from_slice(num);
    line[m + k] = b'\n';
    report_to_kmsg(&line[..m + k + 1]);
}

/// With --trace, reports faults (above). On arm32 misaligned accesses are done
/// for the program either way.
pub fn install_fault_handlers() {
    if st().profile & PROFILE_TRACE == 0 {
        #[cfg(target_arch = "arm")]
        misaligned::install();
        return;
    }
    let act = KSigaction {
        handler: on_fault as *const () as usize,
        flags: SA_SIGINFO | SA_RESETHAND,
        restorer: 0,
        mask: [0; 8 / core::mem::size_of::<usize>()],
    };
    for s in FAULT_SIGNALS {
        #[cfg(target_arch = "arm")]
        let act = if s == misaligned::SIGBUS {
            // SAFETY: the program has no thread but this.
            unsafe { misaligned::wrap(act) }
        } else {
            act
        };
        // SAFETY: valid sigaction struct.
        unsafe { sys!(nr::RT_SIGACTION, s, &act as *const KSigaction, 0, 8) };
    }
}

/// Installs the SIGSYS handler. Needed after every exec.
pub fn install_handler() -> isize {
    let act = KSigaction {
        handler: on_sigsys as *const () as usize,
        flags: SA_SIGINFO | SA_NODEFER | SA_RESTART,
        restorer: 0,
        mask: [0; 8 / core::mem::size_of::<usize>()],
    };
    // SAFETY: valid sigaction struct; sigsetsize is 8 on both ABIs.
    unsafe { sys!(nr::RT_SIGACTION, SIGSYS, &act as *const KSigaction, 0, 8) }
}

// ---------------------------------------------------------------------------
// Dispatcher
// ---------------------------------------------------------------------------

// Names that differ between the two ABIs.
#[cfg(target_arch = "aarch64")]
mod alias {
    use nb_abi::nr;
    pub const FSTATAT: u32 = nr::NEWFSTATAT;
    pub const FSTAT: u32 = nr::FSTAT;
    pub const FCHOWN: u32 = nr::FCHOWN;
    pub const GETUID: u32 = nr::GETUID;
    pub const GETEUID: u32 = nr::GETEUID;
    pub const GETGID: u32 = nr::GETGID;
    pub const GETEGID: u32 = nr::GETEGID;
    pub const GETRESUID: u32 = nr::GETRESUID;
    pub const GETRESGID: u32 = nr::GETRESGID;
    pub const GETGROUPS: u32 = nr::GETGROUPS;
    pub const SETUID: u32 = nr::SETUID;
    pub const SETGID: u32 = nr::SETGID;
    pub const SETREUID: u32 = nr::SETREUID;
    pub const SETREGID: u32 = nr::SETREGID;
    pub const SETRESUID: u32 = nr::SETRESUID;
    pub const SETRESGID: u32 = nr::SETRESGID;
    pub const SETFSUID: u32 = nr::SETFSUID;
    pub const SETFSGID: u32 = nr::SETFSGID;
    pub const SETGROUPS: u32 = nr::SETGROUPS;
}
#[cfg(target_arch = "arm")]
mod alias {
    use nb_abi::nr;
    pub const FSTATAT: u32 = nr::FSTATAT64;
    pub const FSTAT: u32 = nr::FSTAT64;
    pub const FCHOWN: u32 = nr::FCHOWN32;
    pub const GETUID: u32 = nr::GETUID32;
    pub const GETEUID: u32 = nr::GETEUID32;
    pub const GETGID: u32 = nr::GETGID32;
    pub const GETEGID: u32 = nr::GETEGID32;
    pub const GETRESUID: u32 = nr::GETRESUID32;
    pub const GETRESGID: u32 = nr::GETRESGID32;
    pub const GETGROUPS: u32 = nr::GETGROUPS32;
    pub const SETUID: u32 = nr::SETUID32;
    pub const SETGID: u32 = nr::SETGID32;
    pub const SETREUID: u32 = nr::SETREUID32;
    pub const SETREGID: u32 = nr::SETREGID32;
    pub const SETRESUID: u32 = nr::SETRESUID32;
    pub const SETRESGID: u32 = nr::SETRESGID32;
    pub const SETFSUID: u32 = nr::SETFSUID32;
    pub const SETFSGID: u32 = nr::SETFSGID32;
    pub const SETGROUPS: u32 = nr::SETGROUPS32;
}

/// Handles one intercepted syscall and returns the raw result for the guest.
///
/// `uc` is the `ucontext_t` of the SIGSYS frame, or NULL when called directly
/// through the entry table.
///
/// # Safety
/// `a` holds the guest's syscall arguments; pointers among them are trusted to
/// follow the syscall's contract. `uc` must be NULL or a live signal frame.
pub unsafe fn dispatch(n: u32, a: &[usize; 6], uc: *mut u8) -> isize {
    // SAFETY: single-word counter update; races only lose counts.
    unsafe { (*st_mut()).counters[COUNTER_TRAPS] += 1 };
    let p = |i: usize| a[i] as *const u8;
    let fd = |i: usize| a[i] as i32;
    let u = |i: usize| a[i] as u32;

    // SAFETY: each handler receives the guest's own arguments.
    unsafe {
        // arm32 legacy calls without a dirfd (card V5).
        #[cfg(target_arch = "arm")]
        match n {
            nr::OPEN => return flat(fs::openat(AT_FDCWD, p(0), u(1), u(2))),
            nr::STAT64 => return flat(fs::fstatat(AT_FDCWD, p(0), a[1] as *mut u8, 0)),
            nr::LSTAT64 => {
                return flat(fs::fstatat(
                    AT_FDCWD,
                    p(0),
                    a[1] as *mut u8,
                    AT_SYMLINK_NOFOLLOW,
                ));
            }
            nr::ACCESS => return flat(fs::faccessat(AT_FDCWD, p(0), u(1))),
            nr::READLINK => return flat(fs::readlinkat(AT_FDCWD, p(0), a[1] as *mut u8, a[2])),
            nr::MKDIR => return flat(fs::mkdirat(AT_FDCWD, p(0), u(1))),
            nr::MKNOD => return flat(fs::mknodat(AT_FDCWD, p(0), u(1), u(2))),
            nr::UNLINK => return flat(fs::unlinkat(AT_FDCWD, p(0), 0)),
            nr::RMDIR => return flat(fs::unlinkat(AT_FDCWD, p(0), AT_REMOVEDIR)),
            nr::RENAME => return flat(fs::renameat2(AT_FDCWD, p(0), AT_FDCWD, p(1), 0)),
            nr::SYMLINK => return flat(fs::symlinkat(p(0), AT_FDCWD, p(1))),
            nr::LINK => return flat(fs::linkat(AT_FDCWD, p(0), AT_FDCWD, p(1), 0)),
            nr::CHMOD => return flat(fs::fchmodat(AT_FDCWD, p(0), u(1))),
            nr::CHOWN32 => return flat(fs::fchownat(AT_FDCWD, p(0), u(1), u(2), 0)),
            nr::LCHOWN32 => {
                return flat(fs::fchownat(
                    AT_FDCWD,
                    p(0),
                    u(1),
                    u(2),
                    AT_SYMLINK_NOFOLLOW,
                ));
            }
            nr::TRUNCATE64 => return flat(fs::pass_path(n, a, 0, None)),
            nr::STATFS64 => return flat(fs::statfs(n, a)),
            // Android 4.4's bionic (card E4) uses the calls with a 32-bit
            // length, which the phone refuses: the 64-bit ones take it as a
            // register pair (after a pad register, EABI).
            nr::TRUNCATE | nr::FTRUNCATE => {
                let len = a[1] as u32 as i32 as i64;
                let b = [
                    a[0],
                    0,
                    len as u32 as usize,
                    (len >> 32) as u32 as usize,
                    0,
                    0,
                ];
                return if n == nr::TRUNCATE {
                    flat(fs::pass_path(nr::TRUNCATE64, &b, 0, None))
                } else {
                    raw(nr::FTRUNCATE64 as usize, &b)
                };
            }
            // More of Android 4.4's older calls, which the phone refuses,
            // as the newer ones that replaced them.
            nr::ACCEPT => return raw(nr::ACCEPT4 as usize, &[a[0], a[1], a[2], 0, 0, 0]),
            nr::SEND => return raw(nr::SENDTO as usize, &[a[0], a[1], a[2], a[3], 0, 0]),
            nr::RECV => return raw(nr::RECVFROM as usize, &[a[0], a[1], a[2], a[3], 0, 0]),
            nr::PIPE => return raw(nr::PIPE2 as usize, &[a[0], 0, 0, 0, 0, 0]),
            nr::DUP2 => {
                if a[0] == a[1] {
                    // dup3 refuses equal descriptors; dup2 checks the one.
                    let r = raw(nr::FCNTL64 as usize, &[a[0], 1, 0, 0, 0, 0]);
                    return if r < 0 { r } else { a[1] as isize };
                }
                return raw(nr::DUP3 as usize, &[a[0], a[1], 0, 0, 0, 0]);
            }
            nr::EPOLL_CREATE => {
                if (a[0] as i32) <= 0 {
                    return -(EINVAL as isize);
                }
                return raw(nr::EPOLL_CREATE1 as usize, &[0; 6]);
            }
            nr::EPOLL_WAIT => {
                return raw(nr::EPOLL_PWAIT as usize, &[a[0], a[1], a[2], a[3], 0, 8]);
            }
            nr::INOTIFY_INIT => return raw(nr::INOTIFY_INIT1 as usize, &[0; 6]),
            nr::POLL => {
                let ms = a[2] as i32;
                let ts = [(ms / 1000) as isize, ((ms % 1000) * 1_000_000) as isize];
                let tp = if ms < 0 { 0 } else { ts.as_ptr() as usize };
                return raw(nr::PPOLL as usize, &[a[0], a[1], tp, 0, 8, 0]);
            }
            // The old calls take 32-bit signal sets.
            nr::SIGPROCMASK => {
                let mut set = (a[1] != 0).then(|| (a[1] as *const u32).read_unaligned() as u64);
                // SIG_SETMASK replaces only the 32 signals the old set has:
                // the others stay as they are.
                if a[0] == 2
                    && let Some(s) = set.as_mut()
                {
                    let mut cur = 0u64;
                    rt_sigprocmask(&[0, 0, &mut cur as *mut u64 as usize, 8, 0, 0], uc);
                    *s |= cur & !0xffff_ffff;
                }
                let mut old = 0u64;
                let b = [
                    a[0],
                    set.as_ref().map_or(0, |s| s as *const u64 as usize),
                    if a[2] != 0 {
                        &mut old as *mut u64 as usize
                    } else {
                        0
                    },
                    8,
                    0,
                    0,
                ];
                let r = rt_sigprocmask(&b, uc);
                if r == 0 && a[2] != 0 {
                    (a[2] as *mut u32).write_unaligned(old as u32);
                }
                return r;
            }
            // utimes(path, timeval[2]) as utimensat.
            nr::UTIMES => {
                let tv = a[1] as *const i32;
                let ts: [isize; 4] = if tv.is_null() {
                    [0; 4]
                } else {
                    [
                        tv.read_unaligned() as isize,
                        tv.add(1).read_unaligned() as isize * 1000,
                        tv.add(2).read_unaligned() as isize,
                        tv.add(3).read_unaligned() as isize * 1000,
                    ]
                };
                let tp = if tv.is_null() {
                    0
                } else {
                    ts.as_ptr() as usize
                };
                return flat(fs::utimensat(&[AT_FDCWD as usize, a[0], tp, 0, 0, 0]));
            }
            // I/O priorities (Android 4.4's installd and dalvik): accepted
            // and ignored, like the scheduling the guest cannot change.
            nr::IOPRIO_SET => return 0,
            nr::IOPRIO_GET => return 0x4004, // best effort, level 4
            // sigsuspend(0, 0, mask): never with SIGSYS blocked.
            nr::SIGSUSPEND => {
                let mask = (a[2] as u32 as u64) & !(1u64 << (SIGSYS - 1));
                return raw(
                    nr::RT_SIGSUSPEND as usize,
                    &[&mask as *const u64 as usize, 8, 0, 0, 0, 0],
                );
            }
            nr::SIGPENDING => {
                let mut set = 0u64;
                let r = raw(
                    nr::RT_SIGPENDING as usize,
                    &[&mut set as *mut u64 as usize, 8, 0, 0, 0, 0],
                );
                if r == 0 {
                    (a[0] as *mut u32).write_unaligned(set as u32);
                }
                return r;
            }
            _ => {}
        }

        match n {
            nr::OPENAT => flat(fs::openat(fd(0), p(1), u(2), u(3))),
            nr::OPENAT2 => -(ENOSYS as isize), // libc falls back to openat
            alias::FSTATAT => flat(fs::fstatat(fd(0), p(1), a[2] as *mut u8, u(3))),
            alias::FSTAT => flat(fs::fstat(fd(0), a[1] as *mut u8)),
            nr::STATX => flat(fs::statx(fd(0), p(1), u(2), u(3), a[4] as *mut u8)),
            nr::FACCESSAT | nr::FACCESSAT2 => flat(fs::faccessat(fd(0), p(1), u(2))),
            nr::READLINKAT => flat(fs::readlinkat(fd(0), p(1), a[2] as *mut u8, a[3])),
            nr::CHDIR => flat(fs::chdir(p(0))),
            nr::GETCWD => flat(fs::getcwd(a[0] as *mut u8, a[1])),
            nr::MKDIRAT => flat(fs::mkdirat(fd(0), p(1), u(2))),
            nr::MKNODAT => flat(fs::mknodat(fd(0), p(1), u(2), u(3))),
            nr::UNLINKAT => flat(fs::unlinkat(fd(0), p(1), u(2))),
            nr::RENAMEAT => flat(fs::renameat2(fd(0), p(1), fd(2), p(3), 0)),
            nr::RENAMEAT2 => flat(fs::renameat2(fd(0), p(1), fd(2), p(3), u(4))),
            nr::SYMLINKAT => flat(fs::symlinkat(p(0), fd(1), p(2))),
            nr::LINKAT => flat(fs::linkat(fd(0), p(1), fd(2), p(3), u(4))),
            nr::FCHMODAT => flat(fs::fchmodat(fd(0), p(1), u(2))),
            nr::FCHMOD => flat(fs::fchmod(fd(0), u(1))),
            nr::FCHOWNAT => flat(fs::fchownat(fd(0), p(1), u(2), u(3), u(4))),
            alias::FCHOWN => flat(fs::fchown(fd(0), u(1), u(2))),
            nr::UTIMENSAT => flat(fs::utimensat(a)),
            nr::TRUNCATE => flat(fs::pass_path(n, a, 0, None)),
            nr::STATFS => flat(fs::statfs(n, a)),
            nr::SETXATTR | nr::LSETXATTR | nr::REMOVEXATTR | nr::LREMOVEXATTR => {
                flat(fs::xattr(n, a, true, false))
            }
            nr::GETXATTR | nr::LGETXATTR => flat(fs::xattr(n, a, true, true)),
            nr::FSETXATTR | nr::FREMOVEXATTR => flat(fs::xattr(n, a, false, false)),
            nr::FGETXATTR => flat(fs::xattr(n, a, false, true)),
            nr::LISTXATTR | nr::LLISTXATTR => flat(fs::pass_path(n, a, 0, None)),
            nr::INOTIFY_ADD_WATCH => flat(fs::pass_path(n, a, 1, None)),
            nr::EXECVE => flat(exec::execve(AT_FDCWD, p(0), a[1] as _, a[2] as _)),
            nr::EXECVEAT => flat(exec::execve(fd(0), p(1), a[2] as _, a[3] as _)),
            nr::CHROOT => 0,
            nr::UMASK => {
                let old = st().umask;
                (*st_mut()).umask = u(0) & 0o777;
                old as isize
            }

            alias::GETUID => st().creds.ruid as isize,
            alias::GETEUID => st().creds.euid as isize,
            alias::GETGID => st().creds.rgid as isize,
            alias::GETEGID => st().creds.egid as isize,
            alias::GETRESUID => {
                let c = &st().creds;
                put3(a, [c.ruid, c.euid, c.suid])
            }
            alias::GETRESGID => {
                let c = &st().creds;
                put3(a, [c.rgid, c.egid, c.sgid])
            }
            alias::GETGROUPS => getgroups(a[0], a[1] as *mut u32),
            alias::SETGROUPS => setgroups(a[0], a[1] as *const u32),
            alias::SETUID
            | alias::SETGID
            | alias::SETREUID
            | alias::SETREGID
            | alias::SETRESUID
            | alias::SETRESGID
            | alias::SETFSUID
            | alias::SETFSGID => set_ids(n, a),

            // Real-time policies, which an app may not take (card E11):
            // bionic's 64-bit pthread_create fails when the policy its
            // attributes ask for is refused, and Android 11's Bluetooth
            // stack asks for SCHED_FIFO in every timer_create(SIGEV_THREAD)
            // and aborted without its timers. The thread keeps the normal
            // policy.
            nr::SCHED_SETSCHEDULER | nr::SCHED_SETATTR => {
                let r = raw(n as usize, a);
                let policy = if n == nr::SCHED_SETSCHEDULER {
                    a[1] as u32
                } else if a[1] != 0 {
                    // struct sched_attr { u32 size; u32 sched_policy; ... }
                    (a[1] as *const u32).add(1).read_unaligned()
                } else {
                    0
                };
                const SCHED_FIFO: u32 = 1;
                const SCHED_RR: u32 = 2;
                const SCHED_RESET_ON_FORK: u32 = 0x4000_0000;
                let policy = policy & !SCHED_RESET_ON_FORK;
                if r == -(EPERM as isize) && (policy == SCHED_FIFO || policy == SCHED_RR) {
                    0
                } else {
                    r
                }
            }

            nr::CAPGET => capget(a[0] as *mut u32, a[1] as *mut u32),
            nr::CAPSET => capset(a[0] as *const u32, a[1] as *const u32),

            // vfork as fork (card E4): a vfork child shares this memory
            // until it execs, so the shim's handler running in it would
            // change the parent's state: the handler stack it takes is never
            // given back, and once all are gone the handler runs on guest
            // stacks, too small for it. A copy costs more and is safe; the
            // child only execs or exits. Only without a new stack: the child
            // returns here, on the handler's stack.
            nr::CLONE if a[0] & CLONE_VFORK != 0 && a[1] == 0 => {
                let mut b = *a;
                b[0] &= !(CLONE_VM | CLONE_VFORK);
                raw(nr::CLONE as usize, &b)
            }
            #[cfg(target_arch = "arm")]
            nr::VFORK => raw(nr::CLONE as usize, &[SIGCHLD_NR, 0, 0, 0, 0, 0]),

            nr::RT_SIGACTION => rt_sigaction(a),
            #[cfg(target_arch = "arm")]
            nr::SIGACTION => old_sigaction(a),
            nr::RT_SIGPROCMASK => rt_sigprocmask(a, uc),
            nr::SIGALTSTACK => sigaltstack(a, uc),
            nr::MPROTECT => mprotect_exec(a),
            nr::EPOLL_PWAIT => with_clean_mask(n, a, 4, 5, true),
            nr::EPOLL_CTL => crate::fs::epoll_add(a),
            nr::PPOLL => with_clean_mask(n, a, 3, 4, true),
            nr::PSELECT6 => pselect6(a),

            nr::BIND if net::is_fake_netlink_bind(fd(0), p(1), a[2]) => 0,
            nr::BIND => match net::vsock_addr(false, a) {
                Some(r) => r,
                None => flat(net::bind(a)),
            },
            // A stand-in netlink socket connected to the kernel (Android
            // 12's netd, its sock_diag listener) stays as it is.
            nr::CONNECT if net::is_fake_netlink_bind(fd(0), p(1), a[2]) => 0,
            nr::CONNECT => match net::vsock_addr(true, a) {
                Some(r) => r,
                None => flat(net::with_addr(n, a, 1)),
            },
            nr::GETSOCKNAME | nr::GETPEERNAME => net::sockname(n, a),
            nr::SOCKET => net::socket_netlink(a),
            nr::GETSOCKOPT => net::getsockopt(a),
            nr::SETSOCKOPT => {
                // Downgrade the privileged "force" options to the plain ones
                // (SO_SNDBUF = 7, SO_RCVBUF = 8) and report success either way.
                let mut b = *a;
                b[2] = if a[2] == 32 { 7 } else { 8 };
                raw(n as usize, &b);
                0
            }
            nr::SENDTO => net::sendto(a),
            nr::BPF => crate::ebpf::bpf(a),
            // Trapped by request number: 'b' is binder, 'w' is ashmem,
            // 'F' is the framebuffer, 'G' the goldfish address space, 'I' ion,
            // 'E' input, 'L' loop devices.
            nr::IOCTL if (a[1] >> 8) & 0xff == 0x77 => ashmem::ioctl(a),
            nr::IOCTL if (a[1] >> 8) & 0xff == 0x46 => fbdev::ioctl(a),
            nr::IOCTL if (a[1] >> 8) & 0xff == 0x47 => crate::gfas::ioctl(a),
            nr::IOCTL if (a[1] >> 8) & 0xff == 0x49 => crate::ion::ioctl(a),
            nr::IOCTL if (a[1] >> 8) & 0xff == 0x45 => crate::dev::ioctl(a),
            nr::IOCTL if (a[1] >> 8) & 0xff == 0x4c => crate::loopdev::ioctl(a),
            nr::IOCTL if (a[1] >> 8) & 0xff == 0x62 => binder::ioctl(a),
            nr::IOCTL if (a[1] >> 8) & 0xff == 0x89 => net::ifreq_ioctl(a),
            nr::IOCTL if a[1] & !0xff == 0xae00 => crate::dev::log_ioctl(a),
            // Any other request: only through the entry table (card R4),
            // which sends every ioctl here.
            nr::IOCTL => raw(nr::IOCTL as usize, a),
            nr::MMAP2 => {
                let r = binder::mmap(n, a);
                #[cfg(target_arch = "arm")]
                if !is_err(r) && a[2] & PROT_EXEC != 0 && a[3] & MAP_ANONYMOUS == 0 {
                    short_vectors(r as usize, a);
                }
                r
            }
            nr::CLOSE => binder::close_hook(a),
            nr::TIMERFD_CREATE | nr::TIMER_CREATE => {
                // CLOCK_REALTIME_ALARM -> CLOCK_REALTIME (0),
                // CLOCK_BOOTTIME_ALARM -> CLOCK_BOOTTIME (7).
                let mut b = *a;
                b[0] = if a[0] == 8 { 0 } else { 7 };
                raw(n as usize, &b)
            }
            // Only the guest's own processes.
            nr::KILL => crate::cgroup::kill(n as usize, a),

            // Guest seccomp filters would hide our traps; pretend they were installed.
            nr::SECCOMP => 0,
            nr::PRCTL => 0,
            nr::PRLIMIT64 | nr::SETRLIMIT => set_limit(n, a),
            nr::UNAME => uname(a),
            // The guest's own break, away from the zone (card C7).
            nr::BRK => crate::brk::brk(a[0]),

            // Privileged calls the guest's init expects to succeed (SP2 sections 6 and 8).
            nr::MOUNT => flat(crate::fs::mount(a)),
            nr::UMOUNT2 => flat(crate::fs::umount(a)),
            nr::PIVOT_ROOT
            | nr::SETHOSTNAME
            | nr::SETDOMAINNAME
            | nr::SWAPON
            | nr::SWAPOFF
            | nr::INIT_MODULE
            | nr::SETTIMEOFDAY
            | nr::SYSLOG => 0,
            nr::UNSHARE => crate::fs::unshare(a[0]),
            nr::SETNS => crate::fs::setns(a[0] as i32),
            nr::ACCT => -(ENOSYS as isize),
            nr::REBOOT => loop {
                sys!(nr::EXIT_GROUP, 0);
            },

            _ => {
                (*st_mut()).counters[COUNTER_UNHANDLED] += 1;
                if st().profile & PROFILE_TRACE != 0 {
                    sys::eprint_num(b"unhandled trapped syscall ", n as i64);
                    trace_kmsg(b"nb: unhandled trapped syscall ", n as usize);
                }
                -(ENOSYS as isize)
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Identity (minimal for M1; full semantics are card C1)
// ---------------------------------------------------------------------------

/// # Safety
/// `a[0..3]` must be writable `u32` pointers.
unsafe fn put3(a: &[usize; 6], v: [u32; 3]) -> isize {
    for i in 0..3 {
        if a[i] == 0 {
            return -(EFAULT as isize);
        }
        // SAFETY: caller contract.
        unsafe { (a[i] as *mut u32).write_unaligned(v[i]) };
    }
    0
}

/// # Safety
/// `list` must be writable for `size` entries when `size` is non-zero.
unsafe fn getgroups(size: usize, list: *mut u32) -> isize {
    let c = &st().creds;
    let n = (c.ngroups as usize).min(c.groups.len());
    if size == 0 {
        return n as isize;
    }
    if size < n {
        return -(EINVAL as isize);
    }
    for i in 0..n {
        // SAFETY: caller contract.
        unsafe { list.add(i).write_unaligned(c.groups[i]) };
    }
    n as isize
}

/// # Safety
/// `list` must be readable for `size` entries.
unsafe fn setgroups(size: usize, list: *const u32) -> isize {
    // SAFETY: the state area is writable; list per caller contract.
    unsafe {
        let c = &mut (*st_mut()).creds;
        if size > c.groups.len() {
            return -(EINVAL as isize);
        }
        for i in 0..size {
            c.groups[i] = list.add(i).read_unaligned();
        }
        c.ngroups = size as u32;
    }
    0
}

const CAP_V1: u32 = 0x1998_0330;
const CAP_V2: u32 = 0x2007_1026;
const CAP_V3: u32 = 0x2008_0522;

/// `capget`: answered from the virtual credentials for any pid.
///
/// # Safety
/// `hdr` and `data` follow the `capget` contract.
unsafe fn capget(hdr: *mut u32, data: *mut u32) -> isize {
    if hdr.is_null() {
        return -(EFAULT as isize);
    }
    // SAFETY: caller contract. Header is { version, pid }; each data element
    // is { effective, permitted, inheritable }.
    unsafe {
        let version = hdr.read_unaligned();
        let words = match version {
            CAP_V1 => 1,
            CAP_V2 | CAP_V3 => 2,
            _ => {
                hdr.write_unaligned(CAP_V3);
                return if data.is_null() {
                    0
                } else {
                    -(EINVAL as isize)
                };
            }
        };
        if data.is_null() {
            return 0;
        }
        let c = &st().creds;
        for w in 0..words {
            let shift = 32 * w;
            data.add(3 * w)
                .write_unaligned((c.cap_effective >> shift) as u32);
            data.add(3 * w + 1)
                .write_unaligned((c.cap_permitted >> shift) as u32);
            data.add(3 * w + 2)
                .write_unaligned((c.cap_inheritable >> shift) as u32);
        }
    }
    0
}

/// `capset`: recorded without privilege checks (full semantics: card C1).
///
/// # Safety
/// `hdr` and `data` follow the `capset` contract.
unsafe fn capset(hdr: *const u32, data: *const u32) -> isize {
    if hdr.is_null() || data.is_null() {
        return -(EFAULT as isize);
    }
    // SAFETY: caller contract; the state area is writable.
    unsafe {
        let words = match hdr.read_unaligned() {
            CAP_V1 => 1,
            CAP_V2 | CAP_V3 => 2,
            _ => return -(EINVAL as isize),
        };
        let (mut e, mut p, mut i) = (0u64, 0u64, 0u64);
        for w in 0..words {
            let shift = 32 * w;
            e |= (data.add(3 * w).read_unaligned() as u64) << shift;
            p |= (data.add(3 * w + 1).read_unaligned() as u64) << shift;
            i |= (data.add(3 * w + 2).read_unaligned() as u64) << shift;
        }
        let c = &mut (*st_mut()).creds;
        (c.cap_effective, c.cap_permitted, c.cap_inheritable) = (e, p, i);
    }
    0
}

/// Setting a resource limit. The app may lower its limits but not raise
/// them past the hard limit it was given; a guest that runs as root expects
/// it can (init raises RLIMIT_RTPRIO for services and aborts the child when
/// that fails). The real call is made; a refusal is reported as success and
/// the limit stays as it was.
///
/// # Safety
/// `a` holds the guest's arguments.
unsafe fn set_limit(n: u32, a: &[usize; 6]) -> isize {
    // SAFETY: the guest's own call, unchanged.
    let r = unsafe { raw(n as usize, a) };
    if r == -(EPERM as isize) {
        if n == nr::PRLIMIT64 && a[3] != 0 {
            // The old limit was asked for too: report it.
            let mut b = *a;
            b[2] = 0;
            // SAFETY: as above, reading only.
            return unsafe { raw(n as usize, &b) };
        }
        return 0;
    }
    r
}

/// `uname`, with the release the container's image asks for where it has
/// one (card E9, `ProcState.kernel_release`).
///
/// # Safety
/// `a` holds the guest's arguments.
unsafe fn uname(a: &[usize; 6]) -> isize {
    // SAFETY: the guest's own call, unchanged.
    let r = unsafe { raw(nr::UNAME as usize, a) };
    let rel = &st().kernel_release;
    let len = rel.iter().position(|&c| c == 0).unwrap_or(rel.len());
    if r == 0 && len > 0 {
        // struct utsname: six fields of 65 bytes; the release is the third.
        // SAFETY: the kernel just filled the guest's buffer.
        unsafe {
            let dst = (a[0] as *mut u8).add(2 * 65);
            core::ptr::copy_nonoverlapping(rel.as_ptr(), dst, len.min(64));
            *dst.add(len.min(64)) = 0;
        }
    }
    r
}

/// Permissive id changes: every request succeeds. `u32::MAX` keeps a field.
fn set_ids(n: u32, a: &[usize; 6]) -> isize {
    // SAFETY: the state area is writable.
    let c = unsafe { &mut (*st_mut()).creds };
    let v = |i: usize| a[i] as u32;
    let set = |dst: &mut u32, val: u32| {
        if val != u32::MAX {
            *dst = val;
        }
    };
    match n {
        alias::SETUID => {
            (c.ruid, c.euid, c.suid, c.fsuid) = (v(0), v(0), v(0), v(0));
        }
        alias::SETGID => {
            (c.rgid, c.egid, c.sgid, c.fsgid) = (v(0), v(0), v(0), v(0));
        }
        alias::SETREUID => {
            set(&mut c.ruid, v(0));
            set(&mut c.euid, v(1));
            c.fsuid = c.euid;
        }
        alias::SETREGID => {
            set(&mut c.rgid, v(0));
            set(&mut c.egid, v(1));
            c.fsgid = c.egid;
        }
        alias::SETRESUID => {
            set(&mut c.ruid, v(0));
            set(&mut c.euid, v(1));
            set(&mut c.suid, v(2));
            c.fsuid = c.euid;
        }
        alias::SETRESGID => {
            set(&mut c.rgid, v(0));
            set(&mut c.egid, v(1));
            set(&mut c.sgid, v(2));
            c.fsgid = c.egid;
        }
        alias::SETFSUID => {
            let old = c.fsuid;
            c.fsuid = v(0);
            return old as isize;
        }
        alias::SETFSGID => {
            let old = c.fsgid;
            c.fsgid = v(0);
            return old as isize;
        }
        _ => {}
    }
    0
}

// ---------------------------------------------------------------------------
// Signals (SP2 section 10): SIGSYS must never be blocked or replaced.
// ---------------------------------------------------------------------------

const SIGSYS_BYTE: usize = (SIGSYS - 1) / 8;
const SIGSYS_BIT: u8 = 1 << ((SIGSYS - 1) % 8);

// ---------------------------------------------------------------------------
// Code in data memory (arm32): phones up to Android 2.2 or so ran code from
// any readable memory, and games of the time built with Marmalade ("Airplay")
// copy theirs into malloc's. The first fault of a process that is a jump into
// private anonymous read-write memory makes that mapping executable. Any
// other fault puts the guest's own handler in place, for good, and happens
// again under it.
// ---------------------------------------------------------------------------

#[cfg(target_arch = "arm")]
mod old_code {
    use super::*;
    use core::cell::UnsafeCell;

    pub const SIGSEGV: usize = 11;
    const SEGV_ACCERR: i32 = 2;

    struct Guest(UnsafeCell<KSigaction>);
    // SAFETY: written only by a thread setting the process's SIGSEGV action;
    // two doing so at once race on a real phone too.
    unsafe impl Sync for Guest {}
    static GUEST: Guest = Guest(UnsafeCell::new(KSigaction {
        handler: 0,
        flags: 0,
        restorer: 0,
        mask: [0; 2],
    }));

    /// The action to install for the guest's `act`: ours in front of a
    /// handler, the guest's own for SIG_DFL and SIG_IGN.
    ///
    /// # Safety
    /// None beyond the static's rule above.
    pub unsafe fn wrap(act: KSigaction) -> KSigaction {
        if act.handler <= 1 {
            return act;
        }
        // SAFETY: see GUEST.
        unsafe { *GUEST.0.get() = act };
        KSigaction {
            handler: on_segv as *const () as usize,
            flags: act.flags | SA_SIGINFO,
            ..act
        }
    }

    /// The guest's action ours stands in front of.
    pub fn guest() -> KSigaction {
        // SAFETY: see GUEST.
        unsafe { *GUEST.0.get() }
    }

    pub fn is_ours(act: &KSigaction) -> bool {
        act.handler == on_segv as *const () as usize
    }

    unsafe extern "C" fn on_segv(sig: i32, info: *const i32, uc: *const u8) {
        // SAFETY: the kernel passes a siginfo and a ucontext; plain syscalls.
        unsafe {
            let code = *info.add(2);
            let addr = *info.cast::<u8>().add(SI_ADDR).cast::<usize>();
            let pc = *uc.add(UC_REGS).cast::<usize>().add(REG_LR_SP_PC[2]);
            if code == SEGV_ACCERR
                && pc & !1 == addr & !1
                && let Some((lo, hi)) = data_mapping(addr)
                && make_executable(lo, hi) == 0
            {
                return;
            }
            sys!(nr::RT_SIGACTION, sig, GUEST.0.get(), 0, 8);
            if code <= 0 {
                // Sent, not a fault: it does not come again by itself.
                let (pid, tid) = (sys!(nr::GETPID), sys!(nr::GETTID));
                sys!(nr::TGKILL, pid, tid, sig);
            }
        }
    }

    /// Makes `lo..hi` executable, also when it holds this thread's stack: old
    /// engines allocate both from one heap. SELinux refuses that to an app
    /// (execstack) if the stack pointer lies in the mapping during the call,
    /// so it points at nothing then, with every signal blocked.
    ///
    /// # Safety
    /// `lo..hi` is one mapping of the guest's.
    unsafe fn make_executable(lo: usize, hi: usize) -> isize {
        let (all, mut old) = ([!0u32; 2], [0u32; 2]);
        let ret: isize;
        // SAFETY: nothing uses the stack between the two moves of sp, and no
        // signal can arrive there. r7 is saved by hand, as in sys::raw.
        unsafe {
            sys!(nr::RT_SIGPROCMASK, 2, all.as_ptr(), old.as_mut_ptr(), 8);
            core::arch::asm!("mov {r7}, r7", "mov {sp}, sp", "mov r7, {n}", "mov sp, {none}",
                 "svc 0", "mov sp, {sp}", "mov r7, {r7}",
                 r7 = out(reg) _, sp = out(reg) _,
                 n = in(reg) nr::MPROTECT as usize, none = in(reg) 16usize,
                 inlateout("r0") lo => ret, in("r1") hi - lo, in("r2") 7usize);
            sys!(nr::RT_SIGPROCMASK, 2, old.as_ptr(), 0, 8);
        }
        ret
    }

    /// The private anonymous read-write mapping that holds `addr`.
    fn data_mapping(addr: usize) -> Option<(usize, usize)> {
        let mut buf = [0u8; 1024];
        let (mut len, mut found) = (0, None);
        // SAFETY: plain syscalls on our own buffer.
        unsafe {
            let fd = sys!(
                nr::OPENAT,
                AT_FDCWD,
                c"/proc/self/maps".as_ptr(),
                O_RDONLY | O_CLOEXEC,
                0
            );
            if fd < 0 {
                return None;
            }
            loop {
                let r = sys!(nr::READ, fd, buf.as_mut_ptr().add(len), buf.len() - len);
                if r <= 0 {
                    break;
                }
                len += r as usize;
                let mut at = 0;
                while let Some(end) = buf[at..len].iter().position(|&c| c == b'\n') {
                    found = found.or(holds(&buf[at..at + end], addr));
                    at += end + 1;
                }
                if at == 0 && len == buf.len() {
                    at = len; // no line is this long; give up on it
                }
                buf.copy_within(at..len, 0);
                len -= at;
            }
            sys!(nr::CLOSE, fd);
        }
        found
    }

    /// `line`'s range, if it holds `addr` and is "rw-p" of no file
    /// (`lo-hi perms offset dev inode path`).
    fn holds(line: &[u8], addr: usize) -> Option<(usize, usize)> {
        let mut words = line.split(|&c| c == b' ').filter(|w| !w.is_empty());
        let (range, perms) = (words.next()?, words.next()?);
        let inode = words.nth(2)?;
        let dash = range.iter().position(|&c| c == b'-')?;
        let (lo, hi) = (parse_hex(&range[..dash]), parse_hex(&range[dash + 1..]));
        (perms == b"rw-p" && inode == b"0" && (lo..hi).contains(&addr)).then_some((lo, hi))
    }
}

// ---------------------------------------------------------------------------
// Misaligned accesses (arm32, `align.rs`): every program has the shim's
// SIGBUS handler, in front of its own or alone. What it cannot do for the
// program puts the guest's action in place, for good, and happens again.
// ---------------------------------------------------------------------------

#[cfg(target_arch = "arm")]
mod misaligned {
    use super::*;
    use crate::align::{Mem, Regs, fix};
    use core::cell::UnsafeCell;

    pub const SIGBUS: usize = 7;
    const BUS_ADRALN: i32 = 1;
    const SA_ONSTACK: usize = 0x0800_0000;
    /// The VFP part of a ucontext: magic, size, d0 to d31.
    const UC_VFP: usize = 232;
    const VFP_MAGIC: u32 = 0x5646_5001;
    const VFP_SIZE: u32 = 8 + 32 * 8;

    struct Guest(UnsafeCell<KSigaction>);
    // SAFETY: as `old_code::Guest`.
    unsafe impl Sync for Guest {}
    static GUEST: Guest = Guest(UnsafeCell::new(KSigaction {
        handler: 0,
        flags: 0,
        restorer: 0,
        mask: [0; 2],
    }));

    /// The action to install for the guest's `act`.
    ///
    /// # Safety
    /// None beyond the static's rule above.
    pub unsafe fn wrap(act: KSigaction) -> KSigaction {
        if act.handler == 1 {
            return act; // SIG_IGN
        }
        // SAFETY: see GUEST.
        unsafe { *GUEST.0.get() = act };
        let flags = if act.handler == 0 {
            SA_RESTART | SA_ONSTACK
        } else {
            act.flags & !SA_RESETHAND
        };
        KSigaction {
            handler: on_bus as *const () as usize,
            flags: flags | SA_SIGINFO,
            ..act
        }
    }

    /// The guest's action ours stands in front of.
    pub fn guest() -> KSigaction {
        // SAFETY: see GUEST.
        unsafe { *GUEST.0.get() }
    }

    pub fn is_ours(act: &KSigaction) -> bool {
        act.handler == on_bus as *const () as usize
    }

    /// Puts ours in place in a new program.
    pub fn install() {
        // SAFETY: valid sigaction struct; GUEST is the default action.
        unsafe {
            let act = wrap(guest());
            sys!(nr::RT_SIGACTION, SIGBUS, &act as *const KSigaction, 0, 8);
        }
    }

    struct Own;
    impl Mem for Own {
        // `ldrb` and `strb` one by one: a word access may be joined with the
        // next into the kind this is about.
        fn read(&mut self, at: u32) -> u32 {
            u32::from_le_bytes(core::array::from_fn(|i| {
                // SAFETY: the program accesses this word itself.
                unsafe { (at as *const u8).wrapping_add(i).read_volatile() }
            }))
        }
        fn write(&mut self, at: u32, v: u32) {
            for (i, b) in v.to_le_bytes().into_iter().enumerate() {
                // SAFETY: as above.
                unsafe { (at as *mut u8).wrapping_add(i).write_volatile(b) };
            }
        }
        fn half(&mut self, at: u32) -> u16 {
            // SAFETY: the code that just ran; instructions are aligned to 2.
            unsafe { (at as *const u16).read_volatile() }
        }
    }

    unsafe extern "C" fn on_bus(sig: i32, info: *const i32, uc: *mut u8) {
        // SAFETY: the kernel passes a siginfo and a ucontext, whose registers
        // the program gets back at the end; plain syscalls.
        unsafe {
            let code = *info.add(2);
            let regs = &mut *uc.add(UC_REGS).cast::<Regs>();
            let vfp = uc.add(UC_VFP).cast::<u32>();
            let d = (*vfp == VFP_MAGIC && *vfp.add(1) >= VFP_SIZE)
                .then(|| &mut *vfp.add(2).cast::<[u64; 32]>());
            if code == BUS_ADRALN && fix(regs, d, &mut Own) {
                return;
            }
            sys!(nr::RT_SIGACTION, sig, GUEST.0.get(), 0, 8);
            if code <= 0 {
                // Sent, not a fault: it does not come again by itself.
                let (pid, tid) = (sys!(nr::GETPID), sys!(nr::GETTID));
                sys!(nr::TGKILL, pid, tid, sig);
            }
        }
    }
}

/// # Safety
/// Pointers in `a` follow the `rt_sigaction` contract.
unsafe fn rt_sigaction(a: &[usize; 6]) -> isize {
    let act = a[1] as *const KSigaction;
    // SAFETY: caller contract; the state area is writable.
    unsafe {
        if a[0] == SIGSYS {
            let s = &mut (*st_mut()).sig;
            let old = a[2] as *mut KSigaction;
            let prev = KSigaction {
                handler: s.handler as usize,
                flags: s.flags as usize,
                restorer: s.restorer as usize,
                mask: [0; 8 / core::mem::size_of::<usize>()],
            };
            if !act.is_null() {
                let n = act.read_unaligned();
                s.handler = n.handler as u64;
                s.flags = n.flags as u64;
                s.restorer = n.restorer as u64;
            }
            if !old.is_null() {
                old.write_unaligned(prev);
            }
            return 0;
        }
        #[cfg(target_arch = "arm")]
        let seen = {
            let (segv, bus) = (old_code::guest(), misaligned::guest());
            move |r: isize| {
                let old = a[2] as *mut KSigaction;
                if r == 0 && !old.is_null() {
                    let was = old.read_unaligned();
                    if old_code::is_ours(&was) {
                        old.write_unaligned(segv);
                    } else if misaligned::is_ours(&was) {
                        old.write_unaligned(bus);
                    }
                }
                r
            }
        };
        #[cfg(not(target_arch = "arm"))]
        let seen = |r: isize| r;
        if act.is_null() {
            return seen(raw(nr::RT_SIGACTION as usize, a));
        }
        // With --trace the fault reporter keeps its signals.
        if st().profile & PROFILE_TRACE != 0 && FAULT_SIGNALS.contains(&a[0]) {
            return 0;
        }
        // Remove SIGSYS from the mask applied while the guest's handler runs.
        let mut copy = act.read_unaligned();
        let bytes = copy.mask.as_mut_ptr().cast::<u8>();
        *bytes.add(SIGSYS_BYTE) &= !SIGSYS_BIT;
        #[cfg(target_arch = "arm")]
        if a[0] == old_code::SIGSEGV {
            copy = old_code::wrap(copy);
        } else if a[0] == misaligned::SIGBUS {
            copy = misaligned::wrap(copy);
        }
        let mut b = *a;
        b[1] = &copy as *const KSigaction as usize;
        seen(raw(nr::RT_SIGACTION as usize, &b))
    }
}

// ---------------------------------------------------------------------------
// Alternate signal stacks (card E5): a guest's is replaced with a larger one.
//
// A guest signal handler on its alternate stack that makes a trapped syscall
// gets a second signal frame (SIGSYS) on the same stack, which a real phone
// never has. An arm64 frame is about 4.6 KiB (more with SVE), and Android 5's
// bionic gives each thread 8 KiB (SIGSTKSZ; 16 KiB from Android 6): the
// kernel could not push the SIGSYS frame and killed the process with
// SIGSEGV. That turned every crash handler's re-raised SIGPIPE or SIGABRT
// into exit 139. The shim's own work already runs on its pool stacks.
// ---------------------------------------------------------------------------

/// Stacks smaller than this are replaced.
const ALT_MIN: usize = 64 * 1024;
/// The replacement's usable size. Odd on purpose: it marks a stack as the
/// shim's (no guest uses it), so the header page can be found again.
const ALT_SIZE: usize = 64 * 1024 - 8;
/// A page in front of the replacement, with the guest's own stack.
const ALT_HDR: usize = 4096;
const ALT_MAP: usize = ALT_HDR + 64 * 1024;
const ALT_MAGIC: usize = 0x4e42_4153; // "NBAS"
const SS_ONSTACK: i32 = 1;
const SS_DISABLE: i32 = 2;

/// The kernel's `stack_t`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct StackT {
    sp: usize,
    flags: i32,
    size: usize,
}

/// The header page: what the guest asked for.
#[repr(C)]
struct AltHdr {
    magic: usize,
    sp: usize,
    size: usize,
}

/// The header of the shim's stack `s` is, if it is one.
fn alt_hdr(s: &StackT) -> Option<*mut AltHdr> {
    if s.flags & SS_DISABLE != 0 || s.size != ALT_SIZE || s.sp < ALT_HDR {
        return None;
    }
    let h = (s.sp - ALT_HDR) as *mut AltHdr;
    // SAFETY: a stack of exactly ALT_SIZE is one of ours, with its header
    // page mapped right below it.
    (unsafe { (*h).magic } == ALT_MAGIC).then_some(h)
}

fn alt_free(h: *mut AltHdr) {
    // SAFETY: the mapping alt_hdr found, no longer the thread's stack.
    unsafe { sys!(nr::MUNMAP, h as usize, ALT_MAP) };
}

/// The new stack also goes into the SIGSYS frame `uc`: `rt_sigreturn` sets the
/// frame's stack again, which undid the change for every program that makes
/// the syscall itself (Go's runtime then dies of its first `SIGURG`).
///
/// # Safety
/// Pointers in `a` follow the `sigaltstack` contract; `uc` as in `dispatch`.
unsafe fn sigaltstack(a: &[usize; 6], uc: *mut u8) -> isize {
    let new = a[0] as *const StackT;
    let old = a[1] as *mut StackT;
    let mut cur = StackT::default();
    // SAFETY: valid out pointer.
    let r = unsafe { sys!(nr::SIGALTSTACK, 0, &mut cur as *mut StackT) };
    if is_err(r) {
        return r;
    }
    let cur_hdr = alt_hdr(&cur);
    // The guest's own values, with the kernel's flags, but SS_ONSTACK: this
    // code runs on a pool stack. The arguments lie on the guest's.
    let mut report = cur;
    let at = a.as_ptr() as usize;
    let on_stack = cur.flags & SS_DISABLE == 0 && at >= cur.sp && at - cur.sp < cur.size;
    if on_stack {
        // The real stack: Go's runtime checks that its handler is inside.
        report.flags |= SS_ONSTACK;
    } else if let Some(h) = cur_hdr {
        // SAFETY: our header page.
        unsafe {
            report.sp = (*h).sp;
            report.size = (*h).size;
        }
    }
    if !new.is_null() {
        // SAFETY: caller contract.
        let n = unsafe { new.read_unaligned() };
        if on_stack {
            return -(EPERM as isize);
        }
        let mut set = n;
        let mut mine = None;
        if n.flags & SS_DISABLE == 0 && n.size < ALT_MIN {
            // SAFETY: fresh anonymous mapping.
            let m = unsafe {
                mmap(
                    0,
                    ALT_MAP,
                    PROT_READ | PROT_WRITE,
                    MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE,
                    -1,
                    0,
                )
            };
            if !is_err(m) {
                let h = m as usize as *mut AltHdr;
                // SAFETY: the new mapping's first page.
                unsafe {
                    h.write(AltHdr {
                        magic: ALT_MAGIC,
                        sp: n.sp,
                        size: n.size,
                    })
                };
                set = StackT {
                    sp: m as usize + ALT_HDR,
                    flags: n.flags,
                    size: ALT_SIZE,
                };
                mine = Some(h);
            }
        }
        // SAFETY: valid stack_t.
        let r = unsafe { sys!(nr::SIGALTSTACK, &set as *const StackT, 0) };
        if is_err(r) {
            if let Some(h) = mine {
                alt_free(h);
            }
            return r;
        }
        if !uc.is_null() {
            // SAFETY: a live signal frame.
            unsafe { uc.add(UC_STACK).cast::<StackT>().write_unaligned(set) };
        }
        // The previous replacement is no longer the thread's stack.
        if let Some(h) = cur_hdr {
            alt_free(h);
        }
    }
    if !old.is_null() {
        // SAFETY: caller contract.
        unsafe { old.write_unaligned(report) };
    }
    0
}

// ---------------------------------------------------------------------------
// Executable memory (syscalls.md section 9, card E5 follow-up)
// ---------------------------------------------------------------------------

const MREMAP_MAYMOVE: usize = 1;
const MREMAP_FIXED: usize = 2;

/// `mprotect` with `PROT_EXEC`. The phone refuses (`EACCES`, SELinux
/// `execmod`) to make a private file mapping executable once it has been
/// written to: what the guest's linker does for a library with text
/// relocations (patch it writable, then back to read and execute), which
/// many old games' native libraries have ("can't protect segments ...
/// Permission denied" on the 7.1 ROM: Angry Birds). Such a range is
/// replaced with an anonymous copy of its bytes, which may be executable,
/// and then protected as asked.
///
/// # Safety
/// Arguments follow the `mprotect` contract.
unsafe fn mprotect_exec(a: &[usize; 6]) -> isize {
    let (addr, len, prot) = (a[0], a[1], a[2]);
    let zone = nb_abi::ZONE_BASE..nb_abi::ZONE_BASE + ZONE_SIZE as usize;
    let end = addr.saturating_add(len);
    if addr < zone.end && end > zone.start {
        return -(ENOMEM as isize);
    }
    // SAFETY: forwarded unchanged.
    let r = unsafe { raw(nr::MPROTECT as usize, a) };
    if r != -(EACCES as isize) || addr & 4095 != 0 || len == 0 {
        return r;
    }
    let len = (len + 4095) & !4095;
    // SAFETY: plain syscalls; the copy reads the guest's own range, made
    // readable first, into a fresh anonymous mapping of the same size.
    unsafe {
        if is_err(sys!(nr::MPROTECT, addr, len, PROT_READ)) {
            return r;
        }
        let tmp = mmap(
            0,
            len,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS,
            -1,
            0,
        );
        if is_err(tmp) {
            return r;
        }
        core::ptr::copy_nonoverlapping(addr as *const u8, tmp as usize as *mut u8, len);
        // The copy takes the range's place in one step.
        let m = sys!(
            nr::MREMAP,
            tmp as usize,
            len,
            len,
            MREMAP_MAYMOVE | MREMAP_FIXED,
            addr
        );
        if is_err(m) {
            sys!(nr::MUNMAP, tmp as usize, len);
            return r;
        }
        sys!(nr::MPROTECT, addr, len, prot)
    }
}

/// Whether this processor does VFP short vectors: it keeps the length in
/// FPSCR then. 64-bit ones do not; nb-a32 does.
#[cfg(target_arch = "arm")]
fn has_short_vectors() -> bool {
    static KNOWN: AtomicUsize = AtomicUsize::new(0);
    let mut k = KNOWN.load(Ordering::Relaxed);
    if k == 0 {
        let got: u32;
        // SAFETY: FPSCR gets its old value back.
        unsafe {
            core::arch::asm!("vmrs {old}, fpscr", "orr {new}, {old}, #0x30000",
                 "vmsr fpscr, {new}", "vmrs {new}, fpscr", "vmsr fpscr, {old}",
                 old = out(reg) _, new = out(reg) got, options(nomem, nostack));
        }
        k = if got & 0x3_0000 != 0 { 2 } else { 1 };
        KNOWN.store(k, Ordering::Relaxed);
    }
    k == 2
}

/// Memory of `len` bytes that a branch from `lo..hi` reaches.
#[cfg(target_arch = "arm")]
fn map_near(lo: usize, hi: usize, len: usize) -> Option<usize> {
    const MIB: usize = 1 << 20;
    for i in 0..24 {
        for at in [hi + i * MIB, lo.wrapping_sub(len + i * MIB)] {
            // SAFETY: a fresh mapping that replaces nothing. A kernel before
            // 4.17 takes the address for a hint only.
            unsafe {
                let r = mmap(
                    at,
                    len,
                    PROT_READ | PROT_WRITE,
                    MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE,
                    -1,
                    0,
                );
                if r as usize == at {
                    return Some(at);
                }
                if !is_err(r) {
                    sys!(nr::MUNMAP, r as usize, len);
                }
            }
        }
    }
    None
}

/// The guest mapped the file of `mmap`'s arguments `a` as code at `base`. If
/// it is an app's library with VFP short vectors and this processor has none,
/// each such instruction becomes a branch to one instruction per element
/// (`vfpvec`). No thread can run the code yet.
///
/// # Safety
/// `base` is what the kernel returned for `a`.
#[cfg(target_arch = "arm")]
unsafe fn short_vectors(base: usize, a: &[usize; 6]) {
    use crate::vfpvec::{MAX_ELEMENTS, branch, find};
    const PAGE: usize = 4096;
    if has_short_vectors() {
        return;
    }
    let mut buf = [0u8; nb_abi::PATH_MAX + 1];
    let path = crate::fs::fd_path(a[4], &mut buf);
    if !path.ends_with(b".so") || !path.windows(11).any(|w| w == b"/root/data/") {
        return;
    }
    // Not beyond the file's end, where reading faults.
    let size = crate::ashmem::size_of(a[4] as i32).max(0) as usize;
    let len = a[1].min(size.saturating_sub(a[5] * PAGE)) & !3;
    let code = base as *const u32;
    // SAFETY: inside the new mapping, which is readable: the loader maps
    // code so, and it is checked here.
    let at = |i: usize| unsafe { code.add(i).read_volatile() };
    if a[2] & PROT_READ == 0 || base & (PAGE - 1) != 0 {
        return;
    }
    let mut words = 0;
    find(len / 4, at, |_, v| words += v.elements() + 1);
    if words == 0 {
        return;
    }
    let bytes = (words * 4 + PAGE - 1) & !(PAGE - 1);
    let Some(thunks) = map_near(base, base + ((a[1] + PAGE - 1) & !(PAGE - 1)), bytes) else {
        return;
    };
    let mut next = thunks;
    // The page made writable last; each goes back before the next.
    let mut open = 0;
    // SAFETY: writes to the new mapping's own pages (private: the file does
    // not change) and to the fresh memory for the thunks, sized above.
    unsafe {
        find(len / 4, at, |i, v| {
            let insn = base + i * 4;
            let n = v.elements();
            debug_assert!(n <= MAX_ELEMENTS);
            let back = next + n * 4;
            let (Some(go), Some(ret)) = (branch(insn, next), branch(back, insn + 4)) else {
                return;
            };
            let page = insn & !(PAGE - 1);
            if page != open {
                if open != 0 {
                    mprotect_exec(&[open, PAGE, a[2], 0, 0, 0]);
                }
                open = 0;
                if is_err(sys!(nr::MPROTECT, page, PAGE, PROT_READ | PROT_WRITE)) {
                    return;
                }
                open = page;
            }
            for k in 0..n {
                (next as *mut u32).add(k).write(v.element(k));
            }
            (back as *mut u32).write(ret);
            (insn as *mut u32).write_volatile(go);
            next = back + 4;
        });
        if open != 0 {
            mprotect_exec(&[open, PAGE, a[2], 0, 0, 0]);
        }
        sys!(nr::MPROTECT, thunks, bytes, PROT_READ | PROT_EXEC);
        const CACHEFLUSH: u32 = 0xf_0002;
        sys!(CACHEFLUSH, thunks, thunks + bytes, 0);
        sys!(CACHEFLUSH, base, base + len, 0);
    }
}

/// The kernel's `struct old_sigaction` (arm32): a one-word signal mask.
#[cfg(target_arch = "arm")]
#[repr(C)]
#[derive(Clone, Copy)]
struct OldSigaction {
    handler: usize,
    mask: u32,
    flags: usize,
    restorer: usize,
}

/// arm32 `sigaction` (the old call), done as `rt_sigaction`: the same
/// SIGSYS rules, and the mask's other word left empty, as the kernel does.
///
/// # Safety
/// Pointers in `a` follow the `sigaction` contract.
#[cfg(target_arch = "arm")]
unsafe fn old_sigaction(a: &[usize; 6]) -> isize {
    let (act, old) = (a[1] as *const OldSigaction, a[2] as *mut OldSigaction);
    let mut new = KSigaction {
        handler: 0,
        flags: 0,
        restorer: 0,
        mask: [0; 2],
    };
    let mut prev = KSigaction {
        handler: 0,
        flags: 0,
        restorer: 0,
        mask: [0; 2],
    };
    // SAFETY: caller contract; `new` and `prev` live across the call.
    unsafe {
        if !act.is_null() {
            let o = act.read_unaligned();
            new = KSigaction {
                handler: o.handler,
                flags: o.flags,
                restorer: o.restorer,
                mask: [o.mask as usize, 0],
            };
        }
        let b = [
            a[0],
            if act.is_null() {
                0
            } else {
                &new as *const KSigaction as usize
            },
            if old.is_null() {
                0
            } else {
                &mut prev as *mut KSigaction as usize
            },
            8,
            0,
            0,
        ];
        let r = rt_sigaction(&b);
        if r == 0 && !old.is_null() {
            old.write_unaligned(OldSigaction {
                handler: prev.handler,
                mask: prev.mask[0] as u32,
                flags: prev.flags,
                restorer: prev.restorer,
            });
        }
        r
    }
}

/// `rt_sigprocmask` from inside the SIGSYS handler. A real call here would be
/// undone when the handler returns, because the kernel restores the mask saved
/// in the signal frame. The change is applied to that saved mask instead.
///
/// # Safety
/// Pointers in `a` follow the `rt_sigprocmask` contract; `uc` is NULL or the
/// current signal frame.
unsafe fn rt_sigprocmask(a: &[usize; 6], uc: *mut u8) -> isize {
    if uc.is_null() {
        // Direct call: the caller's thread mask is the live one. The size
        // is the fourth argument (the old set comes between): read as the
        // third, the strip never happened, and Android 11's pthread_create,
        // which blocks every signal around clone, left new threads with
        // SIGSYS blocked: their first trapped call killed the process.
        // SAFETY: caller contract.
        return unsafe { with_clean_mask(nr::RT_SIGPROCMASK, a, 1, 3, a[0] != 1) };
    }
    if a[3] != 8 {
        return -(EINVAL as isize);
    }
    let (how, set, old) = (a[0], a[1] as *const u64, a[2] as *mut u64);
    // SAFETY: uc is the live frame; guest pointers per caller contract.
    unsafe {
        let saved = uc.add(UC_SIGMASK).cast::<u64>();
        let cur = saved.read_unaligned();
        if !set.is_null() {
            let v = set.read_unaligned();
            let new = match how {
                0 => cur | v,
                1 => cur & !v,
                2 => v,
                _ => return -(EINVAL as isize),
            };
            // SIGKILL (9), SIGSTOP (19) and SIGSYS (31) can never be blocked.
            saved.write_unaligned(new & !((1 << 8) | (1 << 18) | (1 << (SIGSYS - 1))));
        }
        if !old.is_null() {
            old.write_unaligned(cur);
        }
    }
    0
}

/// Passes the syscall with SIGSYS cleared in the signal mask at `a[idx]`
/// (whose size is in `a[size_idx]`).
///
/// # Safety
/// Pointers in `a` follow the syscall's contract.
unsafe fn with_clean_mask(
    n: u32,
    a: &[usize; 6],
    idx: usize,
    size_idx: usize,
    strip: bool,
) -> isize {
    let set = a[idx] as *const u8;
    let size = a[size_idx];
    // SAFETY: caller contract.
    unsafe {
        if set.is_null() || !strip || size <= SIGSYS_BYTE || size > 16 {
            return raw(n as usize, a);
        }
        let mut copy = [0u8; 16];
        core::ptr::copy_nonoverlapping(set, copy.as_mut_ptr(), size);
        copy[SIGSYS_BYTE] &= !SIGSYS_BIT;
        let mut b = *a;
        b[idx] = copy.as_ptr() as usize;
        raw(n as usize, &b)
    }
}

/// # Safety
/// Pointers in `a` follow the `pselect6` contract.
unsafe fn pselect6(a: &[usize; 6]) -> isize {
    // The sixth argument points to { const sigset_t *ss; size_t ss_len; }.
    let pack = a[5] as *const [usize; 2];
    // SAFETY: caller contract.
    unsafe {
        if pack.is_null() {
            return raw(nr::PSELECT6 as usize, a);
        }
        let [set, size] = pack.read_unaligned();
        if set == 0 || size <= SIGSYS_BYTE || size > 16 {
            return raw(nr::PSELECT6 as usize, a);
        }
        let mut copy = [0u8; 16];
        core::ptr::copy_nonoverlapping(set as *const u8, copy.as_mut_ptr(), size);
        copy[SIGSYS_BYTE] &= !SIGSYS_BIT;
        let new_pack = [copy.as_ptr() as usize, size];
        let mut b = *a;
        b[5] = new_pack.as_ptr() as usize;
        raw(nr::PSELECT6 as usize, &b)
    }
}

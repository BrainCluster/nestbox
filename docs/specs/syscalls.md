# SP2 — Syscall interception

Status: accepted for M1 and M2. Informed by spike S2. Bring-up cards (I1, Z1,
Z2) add rows here when they find a missing behaviour; they do not change the
mechanism.

Names below are kernel syscall names. Numbers per ABI live in `nb-abi`
(card A1) and are taken from the kernel UAPI headers in the NDK sysroot.
arm32-only legacy calls (`open`, `stat64`, `access`, `mkdir`, `rename`,
`readlink`, `chmod`, `chown32`, `symlink`, `link`, `unlink`, `rmdir`,
`mknod`, `utimes`, `dup2`, `pipe`, `fork`, `vfork`, `getuid32` and similar)
are converted to their `*at` or modern equivalent at the top of the dispatcher
and then follow the same row (card V5).

## 1. Filter

One classic-BPF program, built by card H1 from a table, installed once per
container (SP1 section 3).

```
load arch
  == AUDIT_ARCH_AARCH64 → A64
  == AUDIT_ARCH_ARM     → A32
  else                  → ALLOW
A64/A32:
  if instruction_pointer in that ABI's zone (SP1 section 1) → ALLOW
  load nr
  for each conditional entry (section 1.1): evaluate → TRAP or continue
  if nr in that ABI's trap set → TRAP
  ALLOW
```

`TRAP` is `SECCOMP_RET_TRAP`. The zone check compares the high word for
equality and the low word against the range, as in `spike_s2.rs`. The trap set
is tested with a balanced binary search over sorted numbers to keep the
program short (limit 4096 instructions; target under 300).

### 1.1 Conditional entries

| Syscall | Trap only when |
|---|---|
| `ioctl` | `(arg1 >> 8) & 0xFF` is `0x62` (binder), `0x77` (ashmem) or `0x45` (evdev) |
| `mmap`, `mmap2` | `arg3 & MAP_ANONYMOUS == 0`, or `arg3 & MAP_FIXED != 0` |
| `mprotect` | `arg2 & PROT_EXEC != 0`, or `arg0` in the zone slab (below) |
| `munmap`, `mremap`, `madvise` | `arg0` in the zone slab: on arm64 the high word of `arg0` equals `0x20`; on arm32 `0xBF00_0000 <= arg0 < 0xC000_0000`. Ranges that start below the zone and run into it are not detected; accepted |
| `prctl` | `arg0` is one of `PR_SET_SECCOMP`, `PR_CAPBSET_READ`, `PR_CAPBSET_DROP`, `PR_SET_KEEPCAPS`, `PR_GET_KEEPCAPS`, `PR_SET_SECUREBITS`, `PR_GET_SECUREBITS`, `PR_SET_NO_NEW_PRIVS`, `PR_CAP_AMBIENT`, `PR_SET_DUMPABLE`, `PR_SET_PDEATHSIG` |
| `socket` | `arg0` is `AF_KEY`, `AF_NETLINK` or `AF_PACKET` |
| `kill`, `tgkill`, `tkill` | always (cheap enough; needed for pid 1 mapping) |

## 2. Dispatcher contract

```rust
/// Returns the value the guest sees in its return register: >= 0 on success, -errno on failure.
fn dispatch(nr: usize, args: &[usize; 6], ctx: Option<&mut SigContext>) -> isize
```

- Entered from the `SIGSYS` handler (`ctx` is the saved register frame) and
  from the entry table (`ctx` is `None`).
- The handler is installed with `SA_SIGINFO | SA_NODEFER | SA_RESTART`. It
  immediately switches to a 256 KiB stack taken from a pool of 64 (claimed
  with one atomic bit each, mapped by the loader, committed lazily) and runs
  the dispatcher there. This is required, not an optimisation: a guest signal
  handler on bionic's 16 KiB signal stack that makes a trapped call would
  otherwise overflow (found with `vold`'s abort path). If the pool is empty
  the dispatcher runs on the guest's stack. A `fork` while another thread is
  in the handler leaks that thread's slot in the child; accepted.
- Must be async-signal-safe and reentrant: no locks held across a real
  syscall, no allocation, no TLS, no panics (panic handler = `exit_group(127)`
  after writing a message to fd 2).
- A syscall with no row in this spec that still traps (for example one the
  platform filter traps) returns `-ENOSYS` and increments
  `state.counters[UNHANDLED]`; the number is logged once to fd 2 when
  `state.profile & TRACE` is set.
- "pass" below means: perform the real syscall with (possibly rewritten)
  arguments through the shim's raw syscall stub, return its result.
- `clone`/`fork`/`vfork` and `rt_sigreturn` are never trapped.
- `execve` on success does not return. `exit`, `exit_group` are not trapped.

## 3. Path calls (cards V3, V4, V6; translation per SP3, metadata per SP4)

| Syscall | Behaviour |
|---|---|
| `openat`, `openat2` | translate; device table lookup first (section 7); `O_NOFOLLOW` rule for hard links; creation metadata; pass. `openat2` is converted to `openat` (kernel 4.19 lacks it), `-ENOSYS` if `resolve` flags are set |
| `newfstatat`, `fstatat64`, `statx`, `fstat`, `fstat64` | translate; pass; overlay metadata |
| `faccessat`, `faccessat2` | translate; pass with mode `F_OK`; apply SP4 section 8 for `X_OK` |
| `readlinkat` | `/proc` self-view rules (section 4) first; else translate, pass, reverse-translate absolute targets |
| `chdir` | translate; pass |
| `fchdir` | not trapped |
| `getcwd` | `readlink("/proc/self/cwd")`, reverse-translate (`ERANGE` if the buffer is too small). A directory below `/data/media/<user>` gets its name in the shared storage, `/storage/emulated/<user>`, as `/proc/self/fd` links do: a game that compared the two did not find its files (2026-12-31). Not cached; see SP1 section 4 |
| `chroot` | success if the target is `/` or `.`, else `-EPERM` |
| `mkdirat`, `mknodat`, `symlinkat` | translate (symlink target per SP3 section 5); pass with real mode; creation metadata |
| `unlinkat`, `renameat`, `renameat2` | translate; hard-link rules; pass |
| `linkat` | emulate (SP3 section 7). From an open file (`/proc/self/fd/<n>`, or `""` with `AT_EMPTY_PATH`), the way an `O_TMPFILE` gets a name: the new name gets a copy of the contents and of the guest owner and mode (card C9; Android 9's `tombstoned` names every tombstone so). Later writes through the descriptor do not reach the copy. `tools/guest/tmpfile.c`: 6 checks |
| `fchmodat`, `fchmod`, `fchownat`, `fchown` | SP4 section 7 |
| `utimensat`, `truncate`, `truncate64` | translate; pass |
| `statfs`, `statfs64` | translate; pass. For paths under `ROOT` set `f_type` to `EXT4_SUPER_MAGIC` |
| `*xattr` family | translate; SP4 section 7 name rules; pass |
| `inotify_add_watch`, `fanotify_mark` | translate; pass |
| `execve`, `execveat` | section 5 |
| `bind`, `connect`, `sendto`, `sendmsg`, `getsockname`, `getpeername`, `recvfrom`, `recvmsg`, `accept`, `accept4` | only for `AF_UNIX` addresses: SP3 section 8; otherwise pass |
| `mount`, `umount2`, `pivot_root`, `swapon`, `swapoff` | section 8 |
| `acct`, `quotactl` | `-ENOSYS` |

`umask`: store in `state.umask`, return the previous value (real umask stays 0).

## 4. `/proc` self-view (card V6)

Applied to guest paths under `/proc/self`, `/proc/thread-self` and
`/proc/<pid>` for any pid:

| Path | Behaviour |
|---|---|
| `…/exe` (`readlink`, `open`) | the guest program: for the own process `state.exe`; for other pids read the link, reverse-translate; if it is a loader path, read that process's `/proc/<pid>/cmdline` argv[1] |
| `…/cwd`, `…/root`, `…/fd/N` (`readlink`) | pass, reverse-translate (`root` → `/`) |
| `…/cmdline` (`open`) | synthesized memfd: the real content minus the first two strings (loader path, guest exe path) |
| `…/maps`, `…/smaps` (`open`) | pass unchanged in M1. (Filtering loader lines and translating paths is a later card if a guest needs it) |
| `/proc/<init host pid>` | also reachable as `/proc/1` |
| `/proc/cpuinfo` (`open`, 32-bit programs) | synthesized memfd: the real content as an ARMv7 phone shows it (`nb-shim`'s `cpuinfo.rs`): a first line `Processor : ARMv7 Processor rev 1 (v7l)`, and 7 for the architecture. The kernel's 32-bit view of an arm64 CPU says `ARMv8` and 8, which no phone of Android 4.4's time did: old Mono (many Unity games) takes the digit after `ARMv` for the instruction set, knows no 8, generates code for the oldest ARM and aborts ("wrong maximal instruction length of instruction r4const"). `nb-a32` writes the same for translated programs |

## 5. exec (card V7)

1. Translate the path; `lstat`/`open` it to return `ENOENT`, `EACCES`
   (SP4 section 8), `ENOEXEC` (neither ELF nor `#!`), `EISDIR` to the guest
   before committing.
2. Read the ELF header to choose the loader by class.
3. Write `ProcState[..used_len]` to a new memfd (no `MFD_CLOEXEC`); set
   `exe` to the normalised guest path first, and the credentials after
   Linux's set-user-ID rule (`nb_abi::exec_creds`, card R7): a program (not
   a script) whose guest mode has the set-user-ID bit gets the file's owner
   as effective, saved and file-system user; set-group-ID with group
   execute likewise for the group. Becoming root this way gives root's
   capabilities (inheritable and bounding set, all effective). Without the
   bits nothing changes; in particular capabilities are not recomputed on
   other execs.
4. `execve(loader, [loader, guest_path, argv...], envp + "NB_FD=<n>")`.
   File descriptors marked close-on-exec close as usual.
5. If the real `execve` fails, close the memfd and return the error.

`execveat` with `AT_EMPTY_PATH` resolves the fd through `/proc/self/fd`.

## 6. Identity and privilege (cards C1, C4, C6)

All of these are answered from `state.creds` and never reach the kernel with
their original meaning.

| Syscall | Behaviour |
|---|---|
| `getuid`, `geteuid`, `getgid`, `getegid`, `getresuid`, `getresgid`, `getgroups` | from `creds` |
| `setuid`, `setgid`, `setreuid`, `setregid`, `setresuid`, `setresgid`, `setfsuid`, `setfsgid`, `setgroups` | Linux semantics evaluated against `creds` (privileged if `euid == 0` or the matching capability is in `cap_effective`); update `creds`. Dropping from uid 0 clears capability sets unless `keep_caps` |
| `capget`, `capset` | read/update `creds` capability sets (versions 1–3) |
| `prctl` (trapped options) | `PR_SET_SECCOMP`: return 0 without installing (guest filters would hide our traps; zygote's app filter is skipped). `PR_SET_NO_NEW_PRIVS`: record, return 0. Capability, keepcaps, securebits, dumpable options: read/update `creds`. `PR_SET_PDEATHSIG`: pass |
| `seccomp` | `SECCOMP_SET_MODE_FILTER` → 0 without installing; `SECCOMP_GET_ACTION_AVAIL` → pass |
| `getpid`, `gettid` | not trapped. The guest sees host pids |
| `getppid` | if the caller's pid is `state.init_pid` → 0; if the real parent is outside the container → 1; else pass |
| `kill`, `tgkill`, `tkill`, `rt_sigqueueinfo`, `rt_tgsigqueueinfo` | pid 1 → `state.init_pid`; pid −1 → send to every container process listed by the supervisor (control socket request), excluding the caller; pid 0 and negative pgids → pass; other pids → pass |
| `setpriority`, `sched_setscheduler`, `sched_setaffinity`, `setrlimit`, `prlimit64`, `ioprio_set` | pass; convert `EPERM`/`EACCES`/`EINVAL` results to success |
| `sethostname`, `setdomainname`, `settimeofday`, `clock_settime`, `adjtimex` (write), `syslog`, `init_module`, `finit_module`, `delete_module` | return 0, no effect (`syslog` read actions return 0 bytes) |
| `reboot` | notify the supervisor on the control socket with the command, then `exit_group(0)` |
| `unshare`, `setns` | return 0, no effect |
| `ptrace` | pass |
| `personality` | pass |
| `socket(AF_NETLINK, …)` | `NETLINK_KOBJECT_UEVENT`, `NETLINK_SELINUX`, `NETLINK_AUDIT`: return a socketpair end that never becomes readable; others pass |

## 7. Devices (card D1 and the device cards)

`state.devices[]` entries: `{ guest_path, kind, st_mode, rdev }`. `openat` of
a normalised guest path that equals an entry is routed by `kind`:

| Kind | Open returns | Later calls |
|---|---|---|
| `Host` | not in the table; handled by a binding (SP3 section 4) | none trapped |
| `Binder` | **as built: see section 14 and SP5.** An eventfd from the broker | `ioctl` trapped by request number; `mmap` with `PROT_READ` redirected to the receive buffer |
| `Ashmem` | **as built: see section 14.** `memfd_create("nb-ashmem")` | `ioctl` trapped by request number, emulated if the fd is such a memfd |
| `Pipe` (`/dev/qemu_pipe`, `/dev/goldfish_pipe`) | `SOCK_STREAM` connection to `sock_dir/pipe`. The first bytes the guest writes (`pipe:<service>\0`) are interpreted by the supervisor, so nothing further is trapped |
| `Evdev(n)` | `SOCK_SEQPACKET` connection to `sock_dir/input<n>` | `ioctl` magic `0x45`: verified like binder; answered from a static description fetched at open |
| `Sink` (`/dev/kmsg`, `/dev/pmsg0`) | `SOCK_DGRAM` connection to `sock_dir/log` | none |
| `Alarm`, `Logger(n)` (legacy profiles) | per card D4 | per card D4 |

`stat` on a device-table path returns the entry's `st_mode` and `rdev` with
uid 0, gid 0. `fstat` on a verified emulated fd does the same.

## 8. Mounts (card C4)

The supervisor owns a virtual mount table. `mount` and `umount2` send a
request on the control socket and return its result; the default is success
with the entry recorded. Special cases: `mount` of `tmpfs` on a directory
creates/clears nothing (the directory under `ROOT` is used as is); `MS_BIND`
onto a path adds a binding only if the supervisor's policy lists it;
`MS_REMOUNT` succeeds. `/proc/mounts`, `/proc/self/mounts` and
`/proc/self/mountinfo` are synthesized from the table (card C5).
`pivot_root`, `swapon`, `swapoff` return 0.

## 9. Memory (SP1 sections 2 and 5)

| Syscall | Behaviour |
|---|---|
| `mmap`/`mmap2` (trapped cases) | range intersects the zone with `MAP_FIXED` → `-ENOMEM`. fd is a verified binder fd → SP5. Otherwise pass |
| `munmap`, `mremap`, `madvise` (trapped case) | the start address is in the zone → `-ENOMEM` (`madvise` → 0, no effect) |
| `mprotect` with `PROT_EXEC` | range intersects the zone → `-ENOMEM`. Pass; if the result is `-EACCES`, replace the range with an anonymous copy (read the bytes, `mmap` anonymous `MAP_FIXED` RW, write back, `mprotect` to the requested protection) and return 0 |
| `mmap2` of a file with `PROT_EXEC`, arm32 | passed, then an app's library (`.so` under the guest's `/data`) is searched for VFP short vectors (`vfpvec.rs`, below) |
| `brk` | emulated: an arena reserved lazily (`PROT_NONE`, 256 MiB on arm64, 64 MiB on arm32) and grown with `mprotect`; `brk(0)` returns `brk_cur`. Reset on exec |

**VFP short vectors** (2026-12-28). ARMv6 code can give FPSCR a length; one
VFP instruction then works on up to eight registers. Libraries of Android 2's
time multiply matrices and copy memory that way (Unity 3 and FMOD, iPhone
ports). 64-bit ARM processors keep the length at 0 and do the first element
only: black screens, crashes, GL errors, but only in the processor's own
32-bit mode, as nb-a32 does know short vectors. The shim looks for
`orr rN, rN, #length` + `vmsr fpscr, rN` in the new mapping and, up to the
next `vmsr fpscr`, replaces each instruction that would be a vector with a
branch to one instruction per element and a branch back. That code goes into
memory within a branch's reach of the library. Changed pages become
anonymous (the `execmod` fallback above); the file stays as it is. Nothing is
done where the processor keeps the length (nb-a32, old phones). Of 880 old
games 19 have such code. Test: `nb.py guest cprog vfpvec --arm32`.

**Misaligned accesses** (2027-01-01, arm32). A processor takes `ldr` and `str`
at any address, but `ldrd`, `strd`, `ldm`, `stm`, `vldr`, `vstr`, `vldm` and
`vstm` only at a multiple of four. 32-bit kernels do such an access for the
program; most 64-bit ones send `SIGBUS`. Old games have them, and so has the
guest's own OpenGL ES library: a command whose length is no multiple of four
leaves its buffer misaligned for the next, which Android 11's compiler writes
with `strd`. The shim's `SIGBUS` handler does what the 32-bit kernel did
(`align.rs`). Not done: pushes (`sp` is never misaligned) and NEON's loads
with an alignment of their own, which 32-bit kernels refuse too. Any other
fault, or a `SIGBUS` that was sent, puts the guest's action in place for good
and reaches it. Test: `nb.py guest cprog align --arm32`.

## 10. Signals (card H3; spike S2 showed a blocked `SIGSYS` is fatal)

The guest must never block, ignore or replace `SIGSYS`, and must not notice
that it cannot.

| Syscall | Behaviour |
|---|---|
| `rt_sigaction(SIGSYS, …)` | do not pass. Store the guest's `sigaction` in `state.sig`, return the previously stored one. The guest's handler is never called for our traps |
| `rt_sigaction` (other signals) | pass with `SIGSYS` removed from `sa_mask`, so it is not blocked while the guest's handler runs |
| `sigaction` (arm32, the old call) | done as `rt_sigaction` with the same rules. 32-bit bionic's `sigaction()` uses it (its `sigset_t` is too small for `rt_sigaction`); untrapped, it replaced the shim's handler and the next trap killed the process with `SIGSYS` |
| either, for `SIGBUS`, arm32 | every program has the shim's handler, in front of its own or alone (`misaligned` in `trap.rs`); queries give the guest's back. See misaligned accesses below |
| either, for `SIGSEGV` with a handler, arm32 | the shim's own handler goes in front (`old_code` in `trap.rs`); queries give the guest's back. Phones of Android 2's time ran code from any readable memory, and Marmalade ("Airplay") games copy theirs into `malloc`'s: a jump into private anonymous read-write memory makes that mapping executable and goes on. If the mapping also holds the thread's stack, SELinux refuses that (`execstack`: it looks where the stack pointer is during the call), so the shim makes the call with the pointer outside it and all signals blocked. Any other fault, or a `SIGSEGV` that was sent, puts the guest's handler in place for good and reaches it. `tools/guest/oldcode.c` (`nb.py guest cprog oldcode --arm32`): 9 checks |
| `rt_sigprocmask` | **never executed for real inside the handler**: the kernel restores the pre-trap mask from the signal frame on return and the change would be lost. The handler applies the change to `uc_sigmask` in the saved frame (minus `SIGKILL`, `SIGSTOP`, `SIGSYS`) and returns the previous value. Found the hard way in M1: without this the guest shell hangs in `wait`. When entered through the entry table there is no frame, and a real call with `SIGSYS` stripped is made |
| `rt_sigsuspend`, `rt_sigtimedwait`, `ppoll`, `pselect6`, `epoll_pwait`, `signalfd4` | copy the mask, clear `SIGSYS`, pass |
| `sigaltstack` | trapped (card E5). A guest stack smaller than 64 KiB is replaced with one of the shim's: 64 KiB less 8 bytes (the odd size marks it), with a header page in front that holds the guest's own address and size. Queries report the guest's values with the kernel's flags; disabling or replacing the stack frees the shim's. Why: a guest handler running on its alternate stack that makes a trapped syscall gets a second signal frame (`SIGSYS`) on that stack. An arm64 frame is about 4.6 KiB, more with SVE, and Android 5's bionic gives threads 8 KiB (`SIGSTKSZ`; 16 KiB from Android 6). The kernel could not push the frame and killed the process with `SIGSEGV`, so every crash handler's re-raised `SIGPIPE` or `SIGABRT` became exit 139. A thread that exits without disabling its stack leaves its 68 KiB of address space mapped (bionic disables it). The new stack also goes into the `SIGSYS` frame's `uc_stack`: `rt_sigreturn` sets that one again, which undid the change for every program that makes the syscall itself. While the thread runs on its alternate stack, a query reports the real stack with `SS_ONSTACK`, and a change fails with `EPERM`, as in the kernel. Go's runtime does both, and an app with Go code died of its first `SIGURG` (2026-12-31). Test: `nb.py guest cprog altstack`, also with `--arm32` |
| `rt_sigreturn` | never trapped. The handler additionally clears `SIGSYS` in the saved `uc_sigmask` of every frame it returns through |

`state.sig` is per process, while masks are per thread. Accepted
simplification: the reported `SIGSYS` mask bit may be wrong in threads other
than the one that set it.

A genuine `SIGSYS` sent by `kill` (no `SYS_SECCOMP` `si_code`) is forwarded to
the guest's stored disposition.

## 11. errno conventions

- Return exactly what Linux would for the emulated semantic; when in doubt
  copy the real kernel's check order (existence before permission).
- Never return `ENOSYS` for a call listed in this document.
- Faults reading guest memory inside the handler: guest pointers are accessed
  only through the kernel (pass the pointer to a real syscall) or after
  `process_vm_readv` on self; a bad pointer returns `-EFAULT`, it does not crash.
  As built (card H4, `sys.rs` `readable`, `guest_strnlen`): nothing below
  32 KiB (Android's `mmap_min_addr`) is readable, without a syscall; above
  that, one byte of each page a read touches is copied with
  `process_vm_readv` first. A string is checked page by page as it is
  scanned. That costs about 0.55 µs per checked page on the F3, against
  3.5 µs for a whole trapped `faccessat`. `tools/guest/h4.c` (`nb.py guest
  cprog h4`) checks 13 bad pointers and 2 good ones at a page edge.

## 12. Implementation status after M1

Implemented in `nb-shim` and covered by `tools/guest/m1.sh` (55 checks, run in
the app sandbox): sections 1 (linear filter, not yet a binary search), 2, 3,
4 (`exe`, `cwd`, `fd`, `cmdline`), 5, 10, and hard links per SP3 section 7.

Simplified for now, to be completed by the named cards:

| Area | Current behaviour | Card |
|---|---|---|
| Identity (section 6) | `get*id` read `creds`; every `set*id` and `setgroups` succeeds without privilege checks; capabilities are not modelled | C1 |
| `getppid`, `tgkill`, `tkill`, pid 1 | not trapped (`kill`: section 21) | C6 |
| `mount` and friends, `unshare`, `setns`, `sethostname`, … | return 0; no virtual mount table | C4 |
| `reboot` | exits the calling process | C4 |
| `brk` | done 2026-12-07 (card C7, `nb-shim/src/brk.rs`): as in section 9's table. Shrinking gives the pages back (`MADV_DONTNEED`) so that they read zeros when the break grows again; a request outside the arena returns the current break. `tools/guest/c7.c` (`nb.py guest cprog c7 [--arm32]`): 13 checks, arm64 and arm32 | C7 |
| Zone protection for `mmap`/`munmap`/`mremap`, the zone check of `mprotect` without `PROT_EXEC` | not trapped | new card C8 |
| `mprotect` with `PROT_EXEC`, `execmod` fallback | done 2026-11-30 (`trap.rs` `mprotect_exec`): the range is copied into a fresh anonymous mapping, which `mremap` puts in its place, then protected as asked. Needed by libraries with text relocations, which the guest's linker patches and makes executable again (old games' native code: Angry Birds on the 7.1 ROM, "can't protect segments ... Permission denied") | |
| `ioctl` devices, `mmap` on binder fds (section 7) | not trapped | D1, D2, B7 |
| Unix socket addresses (SP3 section 8), `AF_NETLINK` | not trapped | new card V8 |
| xattr name rules (SP4 section 7) | path is translated, names pass through | C3 |
| Guest pointers | done 2026-12-07 (card H4): see section 11. Strings (paths, xattr names, `BPF_OBJ_GET`'s path), socket addresses, the length word of `getsockname`/`getpeername` and `execve`'s argument array are checked before they are read. Pointers the handler only passes to the kernel are the kernel's to check. Other handlers' reads (binder, ioctl structures) are not checked yet | H4 |
| `/proc/<pid>/maps` | unchanged | later, if needed |
| arm32 | loader and shim build and the stub ran; **no 32-bit guest program has been run** (the API 25 image is 64-bit only) | V5 stays open |

## 13. Added during init bring-up (M2, card I1)

Everything here was needed to get the stock Android 7.1 `init` through all its
boot stages. Implemented in `nb-shim` (`fs.rs`, `net.rs`, `trap.rs`) and the
launcher (`nb-supervisor/src/bin/nb-run.rs`).

### 13.1 Shim behaviours

| Area | Behaviour |
|---|---|
| `/proc/1[/…]` | rewritten to `/proc/<state.init_pid>` during path translation |
| `/proc/<pid>/attr/*` and `/proc/<pid>/task/<tid>/attr/*`, opened for writing | opens `/dev/null` instead. `setexeccon`, `setsockcreatecon`, `setfscreatecon` succeed and do nothing |
| `/proc/sys/**` | overlay. A file the guest opens for writing is created under `<container>/procsys/` and later reads come from there; anything else is read from the host. The launcher pre-creates `vm/mmap_rnd_bits` and `vm/mmap_rnd_compat_bits`, which init reads before writing and treats as fatal |
| `/dev/kmsg` | bound to `<container>/log/kmsg.log`; `O_APPEND` is added on open |
| `mknod` of null, zero, full, random, urandom, tty, ptmx | creates a symlink to `//dev/<name>`. The doubled slash marks it as a device node: `lstat` reports the host device, `readlink` returns `EINVAL` |
| `mknod` of kmsg (1:11) | creates a symlink to the host file bound at `/dev/kmsg`; opens of `/dev/__kmsg__` also get `O_APPEND`. Android 4.4 and 5.1 init write their kernel log through such a node |
| xattrs `security.*`, `trusted.*` | stored as `user.nb.security.*` / `user.nb.trusted.*` (path and fd variants; `listxattr` is not filtered yet). `getxattr("security.selinux")` on an unlabelled file returns `u:object_r:system_file:s0` |
| `/sys/fs/selinux` | fake, permissive SELinux. Plain files (`enforce`=0, `policyvers`, `mls`, `deny_unknown`=0, `reject_unknown`, `checkreqprot`, `status`, empty `class/`) are real files in `<container>/selinuxfs/`. Transaction files (`create`, `member`, `relabel`, `access`, `context`, `load`, `user`) return a pipe opened read-write and pre-filled with a permissive answer. `statfs` reports `SELINUX_MAGIC`. With no class definitions every `selinux_check_access` is "unknown class" and allowed |
| `capget`, `capset` | read and write the virtual capability sets; no privilege checks |
| `bind`, `connect`, `sendto` with a pathname `AF_UNIX` address | path translated (SP3 section 8, including the long-path fallback). Addresses reported back by the kernel are not reverse-translated yet. `sendmsg` with `msg_name` is not handled yet |
| `socket(AF_NETLINK, NETLINK_KOBJECT_UEVENT \| SELINUX \| AUDIT)` | returns an unconnected unix datagram socket, which never becomes readable. A later `bind` of a netlink address on it returns 0. Other netlink protocols pass through |
| `setsockopt(SO_RCVBUFFORCE / SO_SNDBUFFORCE)` | downgraded to `SO_RCVBUF` / `SO_SNDBUF`, always returns 0 |
| `getsockopt(SO_PEERCRED)` | pid unchanged; uid and gid replaced by the peer's virtual `euid`/`egid`, read from the peer's state area with `process_vm_readv` (a 32-bit process reads a 64-bit peer through `/proc/<pid>/mem`: its `process_vm_readv` cannot address the 64-bit zone above 4 GiB; card E5). Peers that are not guest processes are reported unchanged |
| `kill` | section 21; `kill(-1, sig)` returns 0 without signalling anything (it would hit every process of the host app) |
| Thread name | the loader sets the main thread's name to the guest program's basename |

### 13.2 Launcher (`nb-run run`)

`--boot` starts a fresh guest: clears `dev/socket`, `dev/__properties__`,
`dev/.booting` and `procsys/`, and records the first process's pid in
`<container>/init.pid`. Without `--boot` the command joins a running guest and
resets nothing (and reads `init.pid`).

The guest is started as `/init --second-stage` with `INIT_SECOND_STAGE=true`.
Init's first stage is skipped: it mounts filesystems and loads the SELinux
policy into the kernel, neither of which applies.

Files the launcher writes and binds over guest paths:

| Guest path | Content |
|---|---|
| `/proc/cmdline` | `androidboot.hardware=ranchu androidboot.selinux=permissive qemu=1` |
| `/fstab.ranchu`, `/fstab.ranchu-noencrypt` | one `tmpfs /mnt/nbox` entry. The image's fstab waits 20 s per missing block device; an empty fstab is an error, and init only reaches the later boot stages after a successful `mount_all` |
| `/proc/mounts`, `/proc/self/mounts` | static table (root, dev, devpts, proc, sysfs, system, cache, data; from Android 11 also `/mnt/pass_through/0/emulated`, where installd looks for the shared storage in which it deletes the files of an uninstalled app: they stayed, before 2026-12-31). Without it `vold` reads the host's mounts and tries to unmount them |
| `/proc/filesystems` | static list |
| `/sbin/adbd` | bound to a non-existent path so the service cannot start. The emulator image's adbd listens on TCP 5555, which would expose a guest root shell on the phone's network |
| `/apex/com.android.adbd/bin/adbd` (Android 11 and later) | a script that only sleeps. `system_server` starts `adbd` itself when USB debugging is turned on, which the image's SdkSetup does at a new guest's first boot, and crashes if init cannot start it. It was hidden like the others up to 0.7.2, whose new guests therefore never finished their first boot |
| `init.usb.rc` | a copy that also sets `persist.sys.usb.config` to `none` at `early-boot`: USB debugging is off. Init turns it on for every test build, and some apps do not run with it. SdkSetup turns it on once more at a new guest's first boot; NestboxLocation (`FirstBoot`) turns it off again at once (Android 4.4 and later, ROMs signed with the test keys) |
| `/system/priv-app/MtpDocumentsProvider` (Android 7) | bound to a non-existent path. It asks vold for a FUSE mount the guest cannot have and crashed at every file picker; there is no USB port to serve |
| `Camera2` in `/system/app`, `/system/product/app` and `/product/app` (Android 5.0 and later) | bound to a non-existent path. The app crashes without a camera; NestboxDisplay answers for it (display-input.md section 11) |
| `/vendor/etc/permissions/android.hardware.bluetooth.xml` (Android 11 and later) | a file of `<unavailable-feature>` entries for cameras and Bluetooth, which the ROM's other files announce and the guest lacks; on Android 15 for cameras only (section 23) |

### 13.3 State of the boot

`python tools/nb.py guest boot --seconds 12` on the reference phone: init
parses all `.rc` files, runs every boot stage and starts its services.
Running afterwards: `ueventd`, `logd`, `debuggerd64`, `vold`, `lmkd`,
`installd`, `perfprofd`. Guest `logcat` works
(`nb.py guest run -- /system/bin/logcat -d` while the guest is up).

Every service that uses binder (`servicemanager`, `surfaceflinger`, `zygote`,
`keystore`, the media services, `netd`, …) exits with
"Binder driver could not be opened" and is restarted by init in a loop.
That is the next work item (SP5, SP6, cards B1–B8, D2).

Known wrong but harmless for now: `debuggerd` refuses crash dumps because
`/proc/<pid>/status` shows the host uid (fixed: card E11 gave the file the
guest's ids, and card C9 found `debuggerd` accepting crashes on 7.1, 9 and
13, with tombstones once `linkat` names an `O_TMPFILE`); `init` cannot set `oom_score_adj`,
`ioprio` or write a few `/sys` files; `restorecon` logs errors on host-bound
paths.

## 14. Binder and ashmem (M2, cards B7 and D2)

The device table of section 7 was not built. The two emulated devices are
recognised by path in `openat` (`fs.rs`), and their later calls by argument
values in the seccomp filter, which needs no per-descriptor state.

### 14.1 New conditional traps

| Call | Trapped when | Handler |
|---|---|---|
| `ioctl` | the request is one of the seven binder requests (SP5 section 2.1) | `binder::ioctl` |
| `ioctl` | the request is one of the twelve ashmem request values (both the 32-bit and 64-bit encodings of the ones that take a `size_t`) | `ashmem::ioctl` |
| `mmap` (arm64), `mmap2` (arm32) | the protection argument is exactly `PROT_READ` | `binder::mmap`: redirects the mapping of a binder descriptor to the receive buffer; everything else is re-issued unchanged |
| the same | the flags are exactly `MAP_PRIVATE` | `binder::mmap`: a writable mapping of a read-only ashmem region is refused (14.3); everything else is re-issued unchanged |

Every other `ioctl` and `mmap` stays untrapped. The filter program is now
about 530 instructions; its buffer in `install_filter` holds 1024.

### 14.2 Binder

SP5 sections 4 and 5. Shim state: the process connection, the receive buffer
memfd, the eventfd, the writable shadow mapping, and a table of per-thread
connections, all owned by the pid that opened the device.

### 14.3 Ashmem

`open("/dev/ashmem")` returns `memfd_create("nb-ashmem")`. A descriptor is
recognised as a region, in any process, by its `/proc/self/fd` link starting
with `/memfd:nb-ashmem`. That a region was made read-only is kept as a seal
of the memfd (`F_SEAL_FUTURE_WRITE`, or `F_SEAL_GROW` as a mere mark where
the kernel lacks it). Nothing else is remembered.

| Request | Behaviour |
|---|---|
| `ASHMEM_SET_SIZE` | `ftruncate` to the argument |
| `ASHMEM_GET_SIZE` | the file size |
| `ASHMEM_SET_NAME`, `UNPIN`, `PURGE_ALL_CACHES` | 0 |
| `ASHMEM_SET_PROT_MASK` | without `PROT_WRITE`: seals the region; with it: 0, or `EINVAL` if it is sealed |
| `ASHMEM_GET_NAME` | empty string |
| `ASHMEM_GET_PROT_MASK` | `PROT_READ` if sealed, else `PROT_READ \| PROT_WRITE \| PROT_EXEC` |
| `mmap`, exactly `MAP_PRIVATE`, writable, of a sealed region | `EPERM`; the seal itself refuses shared ones |
| `ASHMEM_PIN` | 0 (`ASHMEM_NOT_PURGED`) |
| `ASHMEM_GET_PIN_STATUS` | 1 (`ASHMEM_IS_PINNED`) |
| an ashmem request on any other descriptor | passed to the kernel |

`fstat` on a region reports a character device (mode `0666`, device 10:61,
uid and gid 0): libcutils refuses a region that does not look like the
device. The check costs one `readlink`, and only for regular files with a
link count of zero.

Differences from the driver: a region can be resized after it was mapped;
of the protection mask only `PROT_WRITE` counts; names are lost; nothing is
ever purged. The mask was ignored until 2026-12-26: WebView of Android 11 to
13 checks it and aborted on every page. Test: `guest cprog ashmemprot`, also
with `--arm32`.

`/dev/binder` and `/dev/ashmem` also exist as placeholder files with
character-device metadata, so `stat`, `access` and `ls` see them.

## 15. Added for the headless boot (M3)

### 15.1 Framebuffer (`nb-shim/src/fbdev.rs`, card Z4)

`open("/dev/graphics/fb0")` returns the supervisor's framebuffer memfd
(`nb-fb0`: two 720×1280 RGBX screens plus a trailer page; layout in
display-input.md section 2), or a private one of the same shape when no
supervisor runs. Recognised like ashmem, by the memfd's name.

| Request | Behaviour |
|---|---|
| `FBIOGET_VSCREENINFO` | 720×1280, virtual 720×2560, 32 bpp, R G B X byte order, 320 dpi physical size, `yoffset` from the memfd |
| `FBIOGET_FSCREENINFO` | id `nestbox`, `smem_len` two screens, true colour, line length 2880, `ypanstep` 1 |
| `FBIOPUT_VSCREENINFO`, `FBIOPAN_DISPLAY` | only `yoffset` is taken (0 or 1280); the mode is fixed |
| `FBIOBLANK` | 0 |

The image's gralloc looks for the software gralloc as
`gralloc.goldfish.default.so`; a binding maps that name to
`gralloc.default.so`.

### 15.2 Emulator pipe (`nb-shim/src/gfpipe.rs`, `nb-supervisor/src/gfpipe.rs`, card G1)

`open` of `/dev/goldfish_pipe`, `/dev/qemu_pipe` or `/dev/android_pipe`
returns a stream socket connected to the supervisor's `run/pipe`
(`SOCK_CLOEXEC`/`SOCK_NONBLOCK` follow the open flags). The guest's first
write names the service. Without a supervisor the open fails with `ENOENT`.
The send buffer is set to 4 MiB, so that a whole video frame fits.

`opengles` goes to the GPU renderer when the guest runs in GPU mode
(display-input.md section 9). `clipboard` and `qemud:fingerprintlisten`
connections are held open and never answered: their clients reconnect or
reread in a tight loop on end of file. `qemud:gps` is held open as well;
with a simulated position (`nb-run --gps`, gps.md) the supervisor writes
NMEA sentences to it once a second, otherwise it is never answered (the
GPS HAL's state thread rereads at once on end of file and kept a core busy
in system_server). `GLProcessPipe` is answered: the guest's GL
library writes a 32-bit confirmation and gets a 64-bit id for its process,
new for each connection, which is then held open (Android 12's library
retries its read forever on end of file, and surfaceflinger never came up;
card E11). Every other service gets end of file.
`--trace-binder` logs each service asked for.

From Android 12 on, guest programs reach the same services over vsock,
port 5000 of the host. A phone refuses an app `AF_VSOCK`, so with the
goldfish profile `socket(AF_VSOCK, …)` gives a unix socket of the same
type; `connect` to that port and context 2 connects it to `run/pipe`, any
other vsock address gets `ECONNRESET`, and `bind` `EADDRNOTAVAIL`. The
first bytes name the service, as on the pipe.

`nestbox:fuse` and `nestbox:appfuse:<mount>/<file>:<flags>` are Nestbox's
own services: the shim's `/dev/fuse` and AppFuse's files (section 16.3).

### 15.3 Other new traps and rules

| Call | Behaviour | Why |
|---|---|---|
| `getsockname`, `getpeername` | a pathname unix address inside the container is reported as the guest path | zygote checks its socket is `/dev/socket/zygote` before every fork |
| `prctl(PR_CAPBSET_DROP)` | 0 | zygote drops the bounding set for every child; capabilities are emulated (SP4) |
| `socket(AF_NETLINK, …)` refused with `EACCES`, `EPERM` or `EPROTONOSUPPORT` | an unconnected unix datagram socket, as for uevent sockets | `netd` opens netfilter and nflog sockets |
| `socket(AF_PACKET, …)` refused with `EACCES` or `EPERM` | the same stand-in; a later `bind` of a packet address on it returns 0 | Android 11's emulator RIL watches the radio interface with a packet socket and crashes (null monitor) when it cannot open one (card E11). The guest's interfaces carry no link-layer traffic, so a socket that stays silent is what root would see |
| `bind` of a netlink address refused with `EACCES` or `EPERM` | 0, after `connect` to the kernel so that the socket gets a port id | `netd` treats a failed route-socket bind as fatal; `ip` compares reply port ids with `getsockname` and waits forever on a mismatch |
| `connect` of a netlink or packet address on a stand-in socket | 0, nothing changes | Android 12's `netd` connects its sock_diag listener to the kernel and dereferences a null listener when that fails (card E11) |
| `bpf` (always trapped, `nb-shim/src/ebpf.rs`) | `BPF_OBJ_GET` of a path under `/sys/fs/bpf/`: for a map the supervisor has a record of (`<run>/bpf/<path>`, written at boot from the image's BPF objects by `nb-supervisor/src/bpfmaps.rs`), that record opened read-only; for anything else (programs) a new memfd named `nb-bpf`. `BPF_OBJ_GET_INFO_BY_FD` reads the record (`struct bpf_map_info`; empty for a memfd). Map updates and program attach and detach return 0 and are forgotten. An array map has every index below its size: a lookup there reads zeros, a key walk visits them, a delete is `EINVAL`. Other maps are empty: lookups, deletes and key walks return `ENOENT`. Everything else `EPERM` | an app may not use the kernel's BPF and Nestbox loads no programs. Android 12's `netd` opens its maps and programs and exits when it cannot, and its restart takes the zygote with it; Android 13's users (`netd`, `gpuservice`) abort when a map's key or value size differs, and system_server reads netd's configuration array (card E11). The guest runs as on a device whose maps hold no rules and no counts |
| `socket(AF_KEY, …)` refused with `EACCES` or `EPERM` | the unix datagram stand-in | Android 13's traffic controller opens and closes one only to make the kernel wait for BPF readers after switching its stats map, and fails the switch when it cannot (card E11) |
| `mkdir` of `/apex/<name>` that already holds an unpacked APEX module (it has `apex_manifest.pb`) | 0: the directory counts as a new, empty mount point; the bind mount onto it is a no-op (section 16) | Android 13's apexd activates flattened modules by creating that directory and binding the module's `/system/apex/<name>` onto it, and skips a module whose `mkdir` fails: it listed none, and the zygote aborted (no ART namespace; card E11) |
| `close` | always trapped; closing a binder descriptor sends `OP_FLUSH` (SP5) before the real close | the driver's `flush`: all threads of the process waiting in a read return `EINTR`. Without it `am` and other `app_process` commands never exit |
| `timerfd_create`, `timer_create` with `CLOCK_REALTIME_ALARM` or `CLOCK_BOOTTIME_ALARM` | the plain clock (`CLOCK_REALTIME`, `CLOCK_BOOTTIME`) | the alarm clocks need `CAP_WAKE_ALARM`; `healthd` and the alarm manager use them. Such timers do not wake a sleeping phone |

Trapping every `close` costs one signal per close in every guest process.
If that shows up in measurements, trap `close` only for descriptor numbers
of binder descriptors (they are duplicates of a high descriptor).

### 15.4 Container changes in `nb-run`

New placeholder device nodes: `/dev/graphics/fb0` (29:0),
`/dev/goldfish_pipe` (10:62); new directory `/dev/input` (the input reader
watches it). The emulator sensors HAL (`sensors.ranchu.so`,
`sensors.goldfish.so`) was hidden until card D5: without an answer on its
pipe it crashed `system_server`. The supervisor answers it now
(sensors.md).

## 16. Added for display, input and storage (M4)

### 16.1 Input device

`open("/dev/input/event0")` returns a socket to the supervisor;
every `ioctl` of type `'E'` is trapped and answered by the shim for such a
socket. Details in display-input.md section 5. The filter gained a masked
compare (`Cond::ArgMaskEq`) for this.

### 16.2 Directory mounts (`nb-shim/src/fs.rs`)

`mount` used to be accepted and ignored. Three kinds now have an effect:

- file system type `sdcardfs`,
- file system type `fuse` on `/mnt/user/<user>/emulated`, whose source is
  always `/data/media`, and
- `MS_BIND` without `MS_REMOUNT`,

when the target is an empty directory. The target is then replaced by a
symlink to the source's host path with `/.` appended. The kernel resolves
paths through it for every guest process, so no shared mount table is
needed. The `/.` marks the link as a mount point:

| Call | On a mount point |
|---|---|
| `stat`, `lstat`, `fstatat` of the path itself | the mounted directory, with `st_dev` XOR `0x00a50000` so that it differs from its parent. Looked for only under `/mnt/` and `/storage` |
| `umount2` | becomes an empty directory again |
| `mount` on it | 0, nothing changes |
| `readlink` | `EINVAL`: a directory is not a link. Below `/mnt/` and `/storage`, as `stat` |
| `readlink` of `/proc/<pid>/fd/<n>`, for a file below `/data/media/<user>` | its name below `/storage/emulated/<user>`, when that is the same file: bionic's `realpath` asks this way from Android 10 on, and MediaProvider refused to index `/data/media/0/…` |

A mount onto a directory that is not empty, and every other kind of
mount, is still accepted and ignored.

What this is for: Android's emulated storage. `vold` starts the `sdcard`
daemon and waits until the mount point's `st_dev` changes. With
`persist.sys.sdcardfs=force_on` (written by `nb-run`) and `sdcardfs` in
the fake `/proc/filesystems`, the daemon mounts `/data/media` with
sdcardfs on `/mnt/runtime/{default,read,write}/emulated` instead of
serving FUSE. init's bind of `/mnt/runtime/default` on `/storage` works
the same way. Every app sees the `default` view: there are no per-app
mount namespaces and no sdcardfs permission filtering.

From Android 11 on, vold always uses FUSE: it opens `/dev/fuse`, mounts it
on `/mnt/user/0/emulated`, binds `/data/media` on
`/mnt/pass_through/0/emulated`, and hands the descriptor to the framework,
which starts MediaProvider's FUSE daemon on it and waits until that has
seen `FUSE_INIT`. An app cannot open `/dev/fuse`, so the volume became
unmountable and `/sdcard` was a plain directory under `/mnt`, emptied at
every boot: no Shared folder, and files lost. Now the mount point leads
to `/data/media` itself, and the daemon gets a stand-in for the device
(section 16.3), which sends it that one request and no other. Two details:
init has made an empty `0` in the mount point by then, which is removed
first; and vold's binds of `/data/media/0/Android/{data,obb}` onto the
same directories seen through the mount are ignored. MediaProvider
therefore does not filter what an app sees by scoped storage, nor learns
of files that apps write by path.

When MediaProvider dies, the framework unmounts the volume and mounts it
again. vold removes the mount point in between, and apps then make
`/storage/emulated/0` and its folders themselves, which on a phone only
root could. The mount found a directory that was not empty and did
nothing, and until 2026-12-26 `/sdcard` was then that plain directory: the
user's files were out of sight, and what apps saved was gone at the next
boot. A real mount hides what is below it, so the shim moves such a
directory aside (`emulated.nb-hidden-00`; `/mnt` is emptied at boot).

`nb-run --boot` empties `/mnt` and `/storage` (tmpfs on a real device),
which also removes the mount points of the previous run.

Differences from real mounts: one global view; files below a mount point
report the real `st_dev`; a mount hides nothing (the target must be
empty); `/proc/mounts` does not list them.

### 16.3 `/dev/fuse` and proxy files (`nb-supervisor/src/appfuse.rs`)

Opening `/dev/fuse` gives one end of a `SOCK_SEQPACKET` pair, so that each
`read` returns one request, as from the device. A thread of the supervisor
serves the other end and starts with `FUSE_INIT`. The request says protocol
7.12, not the kernel's 7.31: from 7.14 on libfuse reads with `splice` into a
non-blocking pipe, which on newer phone kernels does not wait for a socket
(`EAGAIN`; the F3's 4.19 waits). libfuse then ended the session, and the
volume became unmountable.

AppFuse is behind `StorageManager.openProxyFileDescriptor` (Android 8 and
later): an app hands out a descriptor whose content it makes up as it is
read, as apps for cloud storage and archives do. vold mounts
`/mnt/appfuse/<uid>_<mount>` and opens files there by number; the requests
go through system_server to the app. On that mount the shim writes the
mount's name into the descriptor (`fd=` of the options), and vold's opens
go to the supervisor, which asks the app (`LOOKUP`, `OPEN`).

The guest then gets a plain file, since nothing could turn later reads of
the descriptor into requests. It is filled from the app at once, in the
background. vold and system_server pass it on without waiting, because they
hold locks. Until it is full it has the sticky bit and a lock (`flock`) of
the supervisor's, and the shim of the process that receives it over binder
waits for that lock. When its last descriptor closes (inotify), blocks that
differ from what the app gave are written back (`WRITE`, `FSYNC`), then
`RELEASE`.

Differences from a phone: the whole file is loaded at the open, so a large
one from a slow source takes that long, needs the space (256 MB stay free,
else `ENOSPC`), and other opens by the same app wait too; writes reach the
app at the close, not at `fsync`. A read that fails ends the file there.

Android 9's vold mounts only for a caller whose `/proc/<pid>` belongs to the
system and which does not share init's mount namespace. `fstat` therefore
gives uid 1000 for the folder of a process that runs as it (others stay
root's), `/proc/1/ns/mnt` reads as a namespace of its own, and opening
`/proc/<pid>/ns/mnt`, which the phone refuses, gives `/dev/null`; `setns`
is accepted and ignored.

Tested 2026-12-27 with an app of our own on Android 9, 11, 12 and 13: size,
reading 3 MB, `pread`, release, writing back; a slow source, during which
the storage service answers; an app that dies while its file is loaded.

## 17. Served sockets (M5, cards W1 and W2)

`connect` to `/dev/socket/dnsproxyd`, `/dev/socket/fwmarkd` or
`/dev/socket/netd` goes to the socket of the same name in the container's
`run` directory, where the supervisor serves it (network.md). Other calls
on those paths are unchanged.

Android's system server, when its connection to netd is refused, sleeps five
seconds before it tries again, and the boot waits for it. Two cases
(2027-01-01), both a matter of which side is faster:

- **`netd`.** From Android 6 system_server looks up netd's binder service
  once it is connected, so the supervisor opens its socket only when the
  guest's own netd listens. A `connect` that finds no socket yet waits for
  it, up to five seconds (`net.rs`, `connect_netd`). Android 5 and older have
  no such service: the socket is there from the start.
- **`mdns`.** Not served: netd's own. init creates the socket and netd
  listens on it at the end of its start. The shim listens on it as soon as it
  is bound, so an early client is accepted when netd gets there.

## 18. 32-bit guest programs (M6, card R2)

The SDK's emulator image is 64-bit only; Nestbox's own ROM has the arm32
second ABI (`app_process32`, 32-bit audioserver, cameraserver and media
services). What running them took:

- **The program's ELF class picks the loader** in `exec` (as before) and
  now also for the first program `nb-run` starts.
- **Addresses above 2 GiB.** A 64-bit kernel gives 32-bit processes `mmap`
  addresses up to 4 GiB, which are negative as `isize`. A raw result is an
  error only in -4095..-1 (`sys::is_err`); the loader's segment mappings,
  `exec`'s argument arena and the handler stack pool used `< 0` or `> 0`.
  Symptoms: "cannot reserve address space for the program" (exit 126), and
  `execve` from a 32-bit process failing with a garbage error (the 32-bit
  zygote could not run `patchoat`, so system_server aborted with "Unable to
  find a relocated version of image file").
- **The phone's seccomp filter for apps** allows on arm32 only what 32-bit
  bionic calls. The shim's own calls go through it too: `ftruncate` is
  made as `ftruncate64` (`sys::ftruncate`). Plain `ftruncate` was trapped
  by the phone's filter, reached the shim's handler as an unknown call and
  failed with `ENOSYS`, which broke ashmem (`ASHMEM_SET_SIZE`) and with it
  the 32-bit ART heap.
- The old `sigaction` call (section 10).

## 19. The entry table (M6, card R4)

Calls through the entry table (address-space.md section 6) reach the same
dispatcher with `uc` NULL. Nestbox's libc sends it the always-trapped
calls plus every `ioctl` and `mmap`, so the dispatcher also sees calls the
filter would have let through: `ioctl` goes to the binder emulation only
for binder's request type (`'b'`), and any other request not handled by
ashmem, framebuffer or input is made unchanged; `mmap` was already passed
through unless it maps the binder device. Calls whose handlers assume the
filter's selection (`prctl`, `kill`, `socket`) are not sent through the
table.

## 20. Android 4.4 (M7, card E4)

Android 4.4's bionic still makes old arm32 calls that the phone's seccomp
filter for apps refuses (32-bit bionic of Android 5 and later does not use
them). Each is trapped and made as its modern equivalent:

| Old call | Made as |
|---|---|
| `truncate`, `ftruncate` | `truncate64`, `ftruncate64` |
| `accept` | `accept4` with no flags |
| `send`, `recv` | `sendto`, `recvfrom` without an address |
| `pipe` | `pipe2` with no flags |
| `dup2` | `dup3`; equal descriptors return the descriptor if it is open (`dup3` refuses them) |
| `epoll_create`, `epoll_wait` | `epoll_create1`, `epoll_pwait` without a mask |
| `inotify_init` | `inotify_init1` |
| `poll` | `ppoll` (the timeout in ms becomes a timespec) |
| `sigprocmask`, `sigpending`, `sigsuspend` | the `rt_` calls on the old 32-bit mask; `SIG_SETMASK` keeps the upper 32 signals, and `SIGSYS` is never blocked |
| `utimes` | `utimensat` (microseconds become nanoseconds) |
| `ioprio_set`, `ioprio_get` | 0, and the best-effort class at priority 4 |

**`vfork` runs as `fork`** on every version: arm32 `vfork`, and `clone`
with `CLONE_VFORK` and no new stack (bionic's `vfork`, Android 9's
`posix_spawn`). A vfork child shares its parent's memory until it execs,
so the shim's handler running in it changed the parent's state: the
handler stack it took was never given back. The copy costs more and is
safe; such a child only execs or exits.

**Handler stacks.** When every stack of the pool is in use, the handler
maps a temporary one (noted once in the kernel log) instead of running on
the guest's stack, which can be too small for path translation.

**Fault reports.** With `--trace`, the shim reports `SIGSEGV`, `SIGBUS`,
`SIGILL` and `SIGFPE` itself, before the guest's handler (debuggerd's,
which a container cannot serve): pc, lr, sp, the mappings they fall in
and a stack-scan backtrace, written to the guest's `/dev/kmsg`, that is
`<container>/log/kmsg.log` (init's stderr is `/dev/null`). Unhandled
calls are noted there too. Symbolize offsets with the NDK's `llvm-nm`.

**One CPU.** Google's 4.4 images have no memory barriers, so the guest is
kept on one CPU (container-layout.md section 2.6).

## 21. Process groups and `kill` (2026-12-31)

Android gives each service and app a cgroup, `uid_<uid>/pid_<pid>` in `/acct`
(Android 9) or the cgroup v2 root (11 and later, here the guest's `/`), and
ends a program by killing what its `cgroup.procs` lists, again and again
until the list is empty. An app cannot mount cgroups, so these are ordinary
folders. As ordinary files the lists named only the first process, for good:

- each kill was tried 40 times and then failed (0.2 s, up to 1.4 s on a busy
  phone, in the activity manager's thread);
- programs an app had started stayed when the app was stopped;
- the folders were never removed (16,805 in one test phone), and a number
  the phone had given out again could be killed: a process of another app,
  or one of Nestbox's.

The shim (`cgroup.rs`) makes the list when it is opened for reading:

- A process that opens the list of its own pid for writing joins that group
  (`ProcState::cgroup`); fork and exec keep it. Zygote's children do this.
- A process in no such group belongs to the group with its job-control
  group's number: services, whose list init writes.
- Zombies are in no list. The process must be of this container.

`rmdir` of a group gives `EBUSY` while it has processes, and otherwise
removes its `cgroup.procs` with it. A boot removes what the last run left.

`kill` refuses, with `ESRCH`, a process that is not of this guest: one that
runs none of Nestbox's loaders (the app, a supervisor), or one of another
virtual phone. A pid of 0 or below is judged by the group's leader. A process
that is gone or a zombie is left to the kernel.

Android 14 needs nothing more. Android 15 signals a group once, then opens its
`cgroup.events`, reads "populated 1" or "populated 0" and polls the file for a
change. No descriptor of ours can report one, so the wait is in `open`: up to a
quarter of a second, until the group has no processes. Without that file each
kill counted as failed and the folders stayed. `cgroup.kill` does not exist here.

From Android 11 a program finds the groups' places in init's
`/dev/cgroup_info/cgroup.rc`. Init writes none here, so nb-run binds one that
names the guest's `/` as the cgroup v2 root (on 11 since 2026-12-31: every
program that started logged some 40 errors without it).

Test: `nb.py guest cprog cgroup`, also with `--arm32`.

## 22. Android 14 (card E11, 2027-01-01)

Everything here is done only for a guest of API 34 or newer (`PROFILE_APEXD`
in the shim), except where a line says otherwise.

| What Android 14 does | What it gets |
|---|---|
| `apexd` mounts each `.apex` file through a loop device; flattened modules are no longer known. It runs twice: `--bootstrap` for a few modules, then for all | `nb.py rootfs fetch` unpacks every module to `/apex/<name>` and leaves the `.apex` files in place. `/dev/loop-control` and `/dev/block/loop<n>` are memfds that accept apexd's ioctls (`nb-shim/src/loopdev.rs`), and `/sys/block/loop<n>/queue/read_ahead_kb` exists. The mount of a loop device on `/apex/<name>@<version>` becomes a mount link (section 16.2) to the unpacked module. A loop device mounted anywhere else is `ENODEV` |
| apexd's first list of modules and the linker's configuration are each bound twice, first for the modules of the bootstrap stage, then for all | both are links that the shim points at the one init binds last. With the second list the links `/apex/*@*` go, so that the second apexd finds free mount points; nb-run removes them too at every boot |
| `vold` looks at `/data/user/0` itself (`lstat`), onto which it bound `/data/data` | a mount link is a directory there too, with the device of `/data/data`. When vold saw a link, `system_server` wiped the user's data and asked for recovery |
| ART loads no code from a file the process may write (`access(W_OK)`) | the host lets the guest write every file of the container. For regular files of the system and of apps, a process that is not root is answered from the guest's owner and mode (`nb_abi::may_write`) |
| `bpfloader` fails without `/sys/fs/bpf`, and init then shuts the guest down | a script that only sets `bpf.progs_loaded` |
| `netd` takes cgroup v2 only at `/sys/fs/cgroup`, and asks for the program it attached (`BPF_PROG_QUERY`) | the groups' folder is bound there; the query answers one program |
| `system_server` checks owner, mode and SELinux label of what bpfloader pinned for 464XLAT, and aborts | nb-run makes the files with those labels below `<run>/bpf/net_shared` |
| `system_server` starts `adbd` itself when USB debugging is turned on, and crashes when init cannot | `/apex/com.android.adbd/bin/adbd` is a script that sleeps, from Android 11 on. It was hidden before |
| the graphics pipe is `/dev/goldfish_pipe_dprctd` | the same pipe, for every version |
| the graphics encoder asks `rcGetHostExtensionsString` and sends `rcSetProcessMetadata` | the renderer knows both |
| the audio HAL calls `pcm_writei` and `pcm_readi` | `libtinyalsa.so` has them, for every version |

`pm install` refuses apps made for versions before 6.0; see
apps-and-files.md section 1.1.

## 23. Android 15 (card E11, 2027-01-02)

All of section 22, and:

| What Android 15 does | What it gets |
|---|---|
| its linker finds the program with `realpath("/proc/self/exe")`, which opens the link and compares what it finds: it found Nestbox's loader, and no program in an APEX module could link | `open`, `stat` and `statx` of `/proc/<pid>/exe` go to the guest's program, as `readlink` did already |
| init keeps two mount namespaces, "bootstrap" and "default", and starts the services of updatable modules (`netd`) only when it sees itself in the second | `unshare(CLONE_NEWNS)` and `setns` change which of two names init sees at `/proc/self/ns/mnt`. There is one file system all the same |
| `netd` aborts when it can lock the record of a BPF map twice for writing (`F_OFD_SETLK`) | the record's files are opened for reading and writing, so that the kernel keeps the locks |
| the BPF loader is `netbpfload`, in the tethering module | the same script as for `bpfloader` |
| without a Bluetooth adapter it lists no sound outputs at all (`LegacyDeviceRouteController.getAvailableRoutes` is always empty, and a read-only flag makes the rest rely on it). `MediaRouter2` throws on that, and System UI's media card crashed it every 1.5 s while anything with a media session played | an adapter that is off: the Bluetooth features stay announced, so system_server starts its part, and the Bluetooth app in the `btservices` module is covered by an empty folder, as it would crash without a chip, over and over. Turning Bluetooth on does nothing. Apps see a phone with Bluetooth off |
| `/system/lib` exists without 32-bit programs | the ABIs come from `libc.so` in it, not from the folder |

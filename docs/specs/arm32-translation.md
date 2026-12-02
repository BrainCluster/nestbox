# SP-A32 — 32-bit guest programs on 64-bit-only phones

Status: plan (2026-12-02). Nothing is implemented. Cards Y0–Y10 in
TASKS.md (milestone M10).

## 1. The problem

Phones from about 2023 have no AArch32: the POCO F6, Pixels from the 7,
Snapdragon 8 Gen 3 and later. Their kernels refuse 32-bit ELF files
("Exec format error"). Today such a phone cannot start a virtual phone
whose ROM has 32-bit code (container-layout.md section 3): Nestbox's own
4.4 ROM (32-bit only), and the 32-bit zygote of the 5.1, 7.1 and 9 ROMs,
which every 32-bit-only app (most games from before 2019) needs.

Goal: on such phones, every 32-bit guest process runs under a binary
translator, A32/T32 to A64, inside an ordinary 64-bit host process. Phones
with AArch32 keep running 32-bit guests natively, as now. Guest Java code,
the guest's ART and Dalvik, and its 32-bit native libraries all run
unchanged.

## 2. How others do it

### 2.1 VPhoneOS (VPhoneGaGa), proprietary

No public description. What its package (5.2.6, `com.yoyo.snake.rush`)
shows, from the native library names and the strings in its code and
resources (looked at 2026-12-02, nothing run):

- **The same kind of engine as Nestbox's.** `libloader.so` installs a
  seccomp filter ("seccomp SECCOMP_SET_MODE_FILTER success"), and
  `libuserkernel.so` emulates binder, ashmem and ptrace, scans code for
  syscall instructions (`scan_syscall`) and has a vdso syscall entry. The
  GL renderer is `libOpenglRender.so`, emugl as in Nestbox.
- **Mixed ROMs.** A virtual machine is "Mixed (64-bit + 32-bit)",
  "64-bit only" or "32-bit only" (`ROM_BITS_64_32_MIXED`,
  `ROM_BITS_32_ONLY`); the UI recommends Mixed. Guest versions: Android
  4.4.2 (32-bit), 7.1.2, 10, 12, 14 and 15.
- **A built-in translator for the 32-bit processes** of a mixed ROM on a
  64-bit-only CPU: "32-bit binary translation activated",
  `NORMAL_MESSAGE_USING_32BIT_EMULATION`, and a setting to force it
  (`FORCE_32BIT_EMULATION`) when detection goes wrong ("only if your phone,
  a pure 64-bit CPU such as the Snapdragon 8 Gen 3, has black screens or
  crashing apps"). It has presets (stability, compatibility, default,
  performance, extreme), an on-disk translation cache that can be cleared
  (`binary_translator_cache`), and a "32-bit Unity compatible mode",
  offered when "a legacy 32-bit Unity game" is detected. Box64 and FEX
  appear too, but for its separate Windows (Wine, x86) feature. The ARM
  translator's own name is not in the package; it lives in the arm64
  engine or in the downloaded ROM.
- Reviews: free tier is Android 7; slower than native; "Disable child
  process restrictions" in the developer options is needed (Android's
  phantom process limit, which Nestbox meets too).

Conclusion: VPhoneOS runs whole 32-bit guest processes (the 32-bit zygote
and its apps) under its own translator, inside its user-space kernel. That
is the approach this plan takes.

### 2.2 Armbat, open source (Apache 2.0)

<https://github.com/dima-xd/armbat>: runs 32-bit APKs on 64-bit-only phones
without a guest Android. A32 to A64 by **Dynarmic** (a fork with fixes:
FPSR at run boundaries, whole-register VLD1/VST1, VADDHN), one flat 4 GiB
arena whose offsets are guest addresses ("so fastmem works without
translating pointers"), syscalls taken at `SVC #0` and dispatched by r7,
real 32-bit bionic from an Android 7.0 image, and high-level emulation of
JNI, EGL/GLES, OpenSL ES, ANativeWindow and liblog with thunks to the
64-bit host. It shows that Dynarmic runs Android's 32-bit userland on
arm64. Its per-API thunks are the hard part, and Nestbox does not need
them (section 3).

### 2.3 Others

- **Tango** (Xiaomi and OnePlus China builds): a system-level A32
  translator; not available to apps.
- **QEMU user mode**: the right model (a whole Linux process), but its TCG
  is slow, and QEMU's licence (GPL-2.0) cannot be combined with
  Nestbox's GPL-3.0-or-later as a whole.
- **Native bridge** (Android's `ro.dalvik.vm.native.bridge`, as
  `libhoudini`/`libndk_translation`): loads the other ABI's libraries into
  the app's process. A 32-bit app in a 64-bit process needs JNI and
  pointer thunks for every boundary; not for 4.4; Google's own ARM one is
  closed.

## 3. Design

### 3.1 One idea: translate the whole 32-bit process, shim included

On a phone with AArch32, a 32-bit guest process is: the kernel's arm32
compat layer below, Nestbox's arm32 shim (`libnb_loader_32.so`, verified
on the F3 by four ROMs) in the middle, the guest above. On a 64-bit-only
phone, **`nb-a32`, a new 64-bit host program, takes the kernel's place**:

```
  guest code (A32/T32)  ─┐
  arm32 shim, unchanged  ├─ run by the translator (Dynarmic JIT)
  (libnb_loader_32.so)  ─┘
         │ SVC from the shim's zone, or allowed by the filter rules
  nb-a32: arm32 Linux compat layer (syscall numbers, 32-bit structures,
          signals, threads, memory)          ── 64-bit host process
         │
  arm64 kernel
```

So:

- **Nestbox's semantics stay in one place.** Paths, credentials, binder,
  ashmem, devices, `/proc`, exec rules: all of it is the existing arm32
  shim, translated like any guest code. `nb-a32` knows nothing about
  containers.
- **`nb-a32` is a generic job**: what Linux's arm64 kernel does for
  compat tasks (`arch/arm64/kernel/sys32.c`, `kernel/compat.c`,
  `fs/compat*.c`, `signal32.c`), done in user space. It is well defined,
  and **it can be tested against the real thing on the F3**: the same 32-bit
  test program, natively under the kernel and under `nb-a32`, must give the
  same results (Y3).
- **No GL, audio or JNI thunks.** Unlike Armbat, nothing in Nestbox's guest
  crosses into host libraries: GL goes over the renderer's pipe socket,
  sound over the supervisor's devices, binder to the broker; all of it is
  syscalls. The guest's own goldfish GL libraries, HALs, ART and Dalvik run
  translated.
- The guest's seccomp filter becomes a table in `nb-a32`: an `SVC` from
  the shim's zone (`[0xBF00_0000, 0xC000_0000)`) is made for real, after
  compat conversion. An `SVC` from anywhere else that the filter would trap
  (`TRAPS_A32`, `CONDS_A32` in `nb-shim/src/trap.rs`, moved to `nb-abi` so
  both use one list) is delivered to the shim as the kernel would: a
  `SIGSYS` with `SYS_SECCOMP` and a `ucontext`. The rest is made directly.
  The libc fast path (rom-build.md section 6) works unchanged: `__nb_svc`
  finds the entry table at `0xBF40_0000` in the arena.

### 3.2 The translator: Dynarmic

- **Dynarmic** (0BSD): A32 and Thumb frontends, an arm64 backend (oaknut
  emitter), used for 32-bit guests on arm64 hosts by yuzu's Android port and
  by Armbat. C++20 with header dependencies (mcl, oaknut, fmt, Boost
  headers). Built with the NDK as a static library.
- Start from upstream plus Armbat's fixes (its fork's commits); keep our
  own patches as a series in `runtime/nb-a32/dynarmic-patches/`.
- One `Jit` per guest thread (Dynarmic's model); one `ExclusiveMonitor` per
  process. With fastmem, exclusive accesses use the host's own exclusive
  instructions, so `LDREX`/`STREX` on memory shared with other processes
  (futexes, ashmem) stay atomic across processes.
- Memory abort handling (`check_halt_on_memory_access`, `HaltReason::
  MemoryAbort`) gives precise guest state on a fault: needed because ART
  and Dalvik use `SIGSEGV` for implicit null and stack checks.
- New dependency: **needs the maintainer's approval** (TASKS.md rules).

### 3.3 Memory

- **The arena**: 4 GiB reserved `PROT_NONE` at a fixed host address,
  `ARENA_BASE = 0x40_0000_0000` (inside 39-bit address spaces, away from
  the zones). Guest address `a` is host `ARENA_BASE + a`; Dynarmic's
  fastmem pointer is `ARENA_BASE`.
- Guest `mmap`/`munmap`/`mprotect`/`mremap`/`brk` keep the compat kernel's
  rules: top-down allocation below `0xFFFF_0000` (where a 64-bit kernel
  puts a compat task's mmap area, so ART's fixed addresses still work),
  `MAP_FIXED` in the arena, files and shared memory (binder buffers,
  ashmem, gralloc) mapped with `MAP_FIXED` at `ARENA_BASE + a`. `nb-a32`
  keeps its own map of the arena.
- **The kuser helper page** at `0xFFFF_0000` (`__kuser_cmpxchg`,
  `get_tls`, `memory_barrier`): small A32 routines, as Linux provides.
  Android 4.4's bionic may still call them.
- TLS: `set_tls` (`__ARM_NR_set_tls`) sets the guest's TPIDRURO, read with
  `mrc p15` through Dynarmic's coprocessor callbacks.
- `cacheflush` (`__ARM_NR_cacheflush`): invalidates the range in every
  thread's `Jit`. ART's JIT, Dalvik's JIT, Mono and LuaJIT call it.
- `/proc/self/maps` (and other translated processes' maps): rewritten to
  guest addresses, only the arena's mappings; ART and the linker read it.
- Auxv: `AT_HWCAP`/`AT_HWCAP2` for what Dynarmic implements (VFPv4, NEON,
  IDIV, LPAE, AES/SHA if supported), `AT_PLATFORM` `v7l`, no `AT_SYSINFO_EHDR`
  at first (no vdso; `clock_gettime` becomes a syscall, made cheap in
  `nb-a32`).

### 3.4 The compat syscall layer

Every arm32 syscall number maps to an arm64 one; arguments are zero- or
sign-extended and guest pointers become `ARENA_BASE + p` (and are checked
to lie in the arena). About 60 calls also need structure conversion:

| Group | Calls |
|---|---|
| file status | `stat64`, `lstat64`, `fstat64`, `fstatat64`, `statfs64`, `fstatfs64`, `getdents` (old), `ustat` |
| time | `time`, `stime`, 32-bit `timespec`/`timeval` in `nanosleep`, `clock_*`, `select`, `pselect6`, `ppoll`, `futex`, `utimes`, `settimeofday`, `gettimeofday`, `setitimer`, `getitimer`, `timer_*`, `timerfd_*`, `sched_rr_get_interval`, `wait4`/`getrusage`, `sysinfo`, `times` |
| signals | `sigaction` (old), `rt_sigaction`, `sigprocmask`, `rt_sigprocmask`, `sigsuspend`, `rt_sigtimedwait`, `rt_sigqueueinfo`, `sigaltstack`, `sigreturn`, `rt_sigreturn` (section 3.5) |
| I/O | `readv`/`writev`/`preadv`/`pwritev` (`iovec`), `sendmsg`/`recvmsg`/`sendmmsg`/`recvmmsg` (`msghdr`, `cmsghdr` with `SCM_RIGHTS` and `SCM_CREDENTIALS`), `epoll_wait`/`epoll_ctl` (`epoll_event` layout), `fcntl64` (`flock64`), `getsockopt`/`setsockopt` (timeouts, `SO_PEERCRED`), `ioctl` (section 3.4.1) |
| limits, misc | `getrlimit`/`ugetrlimit`/`setrlimit`/`prlimit64`, `uname` (machine `armv8l`), `sysctl`, `ipc`, `personality` |
| processes | `clone` (old argument order), `fork`, `vfork`, `execve`, `exit`, `exit_group`, `set_tid_address`, `set_robust_list` (section 3.6), `waitid` (`siginfo`) |
| ARM-private | `cacheflush`, `set_tls`, `breakpoint`, `usr26`/`usr32` |
| 64-bit arguments | register pairs for `pread64`, `pwrite64`, `truncate64`, `ftruncate64`, `fadvise64_64` (`arm_fadvise64_64` order), `sync_file_range2`, `fallocate`, `readahead`, `_llseek` |

Most of these the shim never makes itself, but guest code does, and the
shim passes them through. The arm32 shim's own calls are a small known set.

#### 3.4.1 `ioctl`

The shim emulates the guest's devices (binder, ashmem, the framebuffer,
input, the pipe devices, audio): those ioctls never reach `nb-a32`. What
reaches the kernel is a short list: terminal ioctls (`TCGETS` and so on:
same layout), `FIONREAD`, `FIONBIO`, `FIOCLEX`, socket `SIOC*` calls with
`ifreq`/`ifconf` (pointer inside `ifconf`), `BLK*` none. Unknown ioctls whose
size field says "no pointer inside" pass through; others fail with
`ENOTTY` and are logged.

### 3.5 Signals

- `nb-a32` holds every host signal. The guest's dispositions, mask and
  alternate stack are kept by `nb-a32` (the kernel only sees the
  translator's own).
- **Asynchronous** (`kill`, `tgkill`, timers, `SIGCHLD`): recorded, the
  thread's `Jit` is halted (`HaltExecution`), and at the block boundary
  `nb-a32` builds a Linux arm32 `rt_sigframe` (`ucontext` with guest
  registers, the VFP/NEON block, the guest mask) on the guest stack or
  alternate stack, and runs the handler. `sigreturn`/`rt_sigreturn` restore
  it. Blocking syscalls are interrupted with the host's own signal and
  restarted or fail with `EINTR` by the `SA_RESTART` rules.
- **Synchronous**: a fault in translated code (fastmem miss, `UDF`, `BKPT`,
  alignment) halts with a memory abort or exception callback at the exact
  guest instruction and becomes the guest's `SIGSEGV`/`SIGBUS`/`SIGILL`/
  `SIGTRAP` with the right `si_addr`. ART's fault handler then works, and
  so do debuggerd's crash dumps.
- **The shim's `SIGSYS`** (section 3.1) is a synchronous signal like the
  others, with `si_syscall`, `si_arch` (`AUDIT_ARCH_ARM`) and `si_call_addr`
  filled as the kernel does.

### 3.6 Threads, fork and exec

- `clone` with `CLONE_VM`: a host thread with its own host stack and its
  own `Jit`; guest registers from the parent, `r0 = 0`, the new TLS and
  stack. `CLONE_CHILD_CLEARTID` and `CLONE_PARENT_SETTID` take host
  addresses of 32-bit words, which the kernel writes correctly. The robust
  list (32-bit layout) is walked by `nb-a32` when a thread exits, since the
  kernel cannot.
- `fork`/`vfork` (vfork runs as fork, as in the shim): a real fork; the
  arena and the code caches are copied with it. **Apps forked from the
  translated zygote inherit its warm cache**, so the framework's code is
  translated once per boot.
- `execve`: the shim's exec handler (syscalls.md section 5) picks the
  loader by ELF class. On a translating host, for a 32-bit target it runs
  `nb-a32` with the 32-bit loader as its first argument (same convention,
  SP1 section 3). A 64-bit target runs natively, so a mixed ROM's 64-bit
  zygote and services are not translated. The supervisor's first spawn
  uses the same rule (4.4's init is 32-bit).

### 3.7 Where `nb-a32` lives

- **A static, non-PIE arm64 executable** (`libnb_a32.so` in
  `nativeLibraryDir`): Rust (`no_std` + `alloc`) for the compat layer,
  signals and memory; C++ Dynarmic with NDK static libc and libc++. The
  guest never touches the host's TPIDR_EL0 or stack, so `nb-a32` may use a
  host libc, unlike the shim.
- **Its own zone** at `0x30_0000_0000` (64 MiB: code, data, the
  per-thread stacks). The guest seccomp filter, inherited across exec, must
  allow syscalls from it: the filter gets a third allowed instruction
  range (SP1 section 1). Translated code itself never makes a syscall, so
  the code caches may lie anywhere.
- The process state (SP1 section 4) gains `translate32: u32` and the host
  path of `nb-a32`. The supervisor sets it from the app's decision
  (section 3.8).

### 3.8 When to translate

- `Build.SUPPORTED_32_BIT_ABIS` empty: translate.
- A virtual phone setting **"Translate 32-bit code"**, off by default:
  forces translation on phones with AArch32 (like VPhoneOS's
  `FORCE_32BIT_EMULATION`). It is how translation is developed and tested
  on the F3, and a fallback for phones whose AArch32 support is broken.
- The app stops refusing 32-bit ROMs on 64-bit-only phones once Y8
  passes (today: container-layout.md section 3, `VmService`, the home
  screen's "needs 32-bit" mark).

## 4. Risks

| Risk | Mitigation |
|---|---|
| Thumb-2 coverage and NEON details in Dynarmic: nearly all of Android's 32-bit code is Thumb-2 | Y0 runs real bionic and ART code first; Armbat's fixes; differential tests against native execution on the F3 |
| Precise faults for ART's implicit checks | Dynarmic memory aborts; fallback: ROM option `-Xno-implicit-checks` style flags for the 32-bit runtime (own ROMs only) |
| Guest JITs that write code without `cacheflush` (old Unity Mono: VPhoneOS has a "Unity compatible mode") | Later (Y10): write-protect pages that hold translated code and invalidate on the fault |
| Memory: one code cache per thread, ART has 15–30 threads | Cache size per `Jit` tuned (Y9); shared cache across a process's threads if Dynarmic allows |
| Speed: everything in a 32-bit app, ART included, is translated | Measure first (Y9): app start, frame time of a GLES2 game, binder round trip, against the F3's native 32-bit run; warm zygote cache; a persistent cache later |
| ptrace (debuggerd, `strace`) on translated processes | Out of scope at first: debuggerd still gets crash signals; full ptrace emulation later |
| C++ and a host libc in a process under the guest's seccomp filter | Y0 checks that a static NDK executable at a fixed base runs there |
| Licence | Dynarmic 0BSD, oaknut MIT, mcl MIT, fmt MIT, Boost BSL-1.0: compatible with GPL-3.0-or-later; listed in the licences screen |

## 5. Testing

- **The F3 is the development phone**: forced translation (section 3.8)
  against native 32-bit runs of the same programs, and the same ROMs.
- `nb-testbins` gets 32-bit conformance programs: syscalls with structure
  output, signals, threads, futexes, fork and exec. `nb.py test a32` runs
  each natively and under `nb-a32` and compares (Y3).
- Then whole ROMs, forced, on the F3: 4.4 (everything translated: `e4`,
  `installtest`, `audiotest`, `keytest`), 7.1 (64-bit native, 32-bit
  zygote translated), a 32-bit GLES2 game.
- **Last, the POCO F6** (64-bit only; the user's personal phone): the
  same suites through adb; screenshots only while Nestbox's display has
  the focus.

## 6. Spike results (card Y0, 2026-12-02)

`runtime/nb-a32` (C++ for the spike; spec section 3.7 keeps Rust for the
real thing) with Dynarmic from Armbat's fork (`dima-xd/dynarmic`,
`dee4fc9a`) and Vita3K's Boost headers, both submodules under
`runtime/nb-a32/third_party`; built by `tools/a32-build.sh` (NDK 29,
CMake 3.31, `DYNARMIC_FRONTENDS=A32`), run by `tools/a32-run.sh <serial>`.

- **It builds and runs where it must.** One static, non-PIE executable at
  `0x30_0000_0000`, 2.7 MB stripped (Dynarmic, libc++, bionic). All its
  syscalls come from its zone: the checks pass under a filter that kills
  any syscall from elsewhere.
- **It runs real Android code.** A static API 29 bionic program; Android
  4.4's dynamic `linker`, `libc.so`, `mksh` (`echo`, arithmetic, `cd`)
  and `toolbox ls -l`, all Thumb-2. A float test (rounding, conversions,
  `VMLA`, sums past 2^24) gives bit-identical results to native 32-bit.
- **Speed** (POCO F3, Snapdragon 870, same benchmark binary): translated
  takes 3.3 to 3.6 times as long as native 32-bit in total; per kernel:
  sieve 2.3×, CRC-32 1.9×, qsort 4.1× (an indirect call per comparison),
  matrix multiply 3.7×. Native 64-bit of the same source is 1.2× faster
  than native 32-bit. No tuning yet (Y9).

Lessons for the cards:

- `madvise` is not advice: allocators rely on `MADV_DONTNEED` reading back
  as zeros (a `calloc` returned old data when the spike ignored it).
- `fstat` through `newfstatat(fd, "", AT_EMPTY_PATH)`: a NULL path fails
  with `EFAULT` on kernel 4.19.
- **Signal returns**: arm64 bionic leaves them to the vDSO trampoline,
  whose `rt_sigreturn` the zone filter kills ("Bad system call" on the
  first handler that returns). Every host handler, Dynarmic's fastmem fault
  handler included, gets `nb-a32`'s own trampoline in the zone
  (`SA_RESTORER`). Part of Y1/Y5.
- Android 4.4's bionic crashes without a property area (null
  dereference), and trusts one only if it is root's and not writable: in
  Nestbox the guest's init and the shim's owners provide that; the spike
  has `--root-owner` and an empty area file.
- The kernel refuses `MADV_MERGEABLE` (4.4's linker asks for it):
  harmless.

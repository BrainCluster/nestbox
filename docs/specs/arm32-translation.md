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
  is delivered to the shim as the kernel would: a `SIGSYS` with
  `SYS_SECCOMP` and a `ucontext`. The rest is made directly.
- **The filter itself is the shim's** (card Y1): the arm32 loader installs
  its usual program, which covers both architectures (`install_filter`
  builds the arm64 and the arm32 rules whatever it is compiled for).
  `nb-a32` hands that program to the kernel, where its arm64 rules apply to
  native 64-bit programs and to `nb-a32` itself (whose zone is a second
  untrapped range of the arm64 rules, `ZONE_BASE_A32`), and keeps a copy
  that it runs, as the kernel would, on every guest `SVC` (`seccomp_data`
  with `AUDIT_ARCH_ARM`, the guest's pc and arguments). One program, the
  kernel's exact decisions. Across `execve` the copy travels to the next
  `nb-a32` in a memfd (the loader does not install it again).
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
  process (unused since patch 0010, section 9.7). With fastmem, exclusive accesses use the host's own exclusive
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
  IDIV, LPAE; `AT_HWCAP2` AES, SHA2 and CRC32, never 0: with 0, BoringSSL
  reads the features from `/proc/cpuinfo`, the 64-bit CPU's, and picks
  PMULL and SHA1, which Dynarmic's A32 decoder lacks), `AT_PLATFORM` `v7l`, no `AT_SYSINFO_EHDR`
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

- **Mirrored onto the host** (as built in Y5): the guest's dispositions and
  blocked mask are the host thread's. A guest `SIG_DFL` or `SIG_IGN` is the
  host's too (with `SA_NOCLDSTOP`/`SA_NOCLDWAIT` for `SIGCHLD`), and a
  signal the guest blocks is blocked on the host. The kernel then queues,
  ignores, picks the receiving thread and applies default actions exactly
  as for a native process, and `sigwait`, `rt_sigtimedwait` and `signalfd`
  (ART's signal catcher) work unchanged. Only a signal with a guest handler
  reaches `nb-a32`'s host handler, which queues it for the thread and halts
  its `Jit` (`HaltExecution`).
- **Blocking calls** go through `safe()` (QEMU's `safe_syscall`): the call
  is not made when a guest signal waits, and a signal that arrives between
  that check and the `svc` moves the pc to an `EINTR` return, so it is
  never lost while the call blocks. A call interrupted only by a host
  wake-up is made again; otherwise `SA_RESTART` and the restartable-call
  list decide between `EINTR` and making the `SVC` again after the handler.
- **Frames**: the arm32 `rt_sigframe` (siginfo, `ucontext` with the VFP
  block) or the old `sigframe`, on the guest stack or alternate stack;
  `lr` is the guest's `SA_RESTORER` or the kernel's own return code in the
  vectors page. `sigreturn` restores registers (the Thumb bit too), VFP,
  mask and alternate stack.
- **Synchronous faults**: the memory callbacks check the guest's own map
  and protections; a refused access stops translated code with the pc on
  the instruction (Dynarmic's `check_halt_on_memory_access`, Armbat's fork)
  and becomes `SIGSEGV` (`SEGV_MAPERR`/`SEGV_ACCERR`, `si_addr`, FSR's
  write bit), forced as the kernel forces faults. `UDF` and undefined
  instructions become `SIGILL`, `BKPT` `SIGTRAP`. Dynarmic removed loads
  whose value is unused, faults and all; patched (section 6).
- **The shim's `SIGSYS`** comes from running the filter (section 3.1), with
  `si_syscall`, `si_arch` and `si_call_addr` as the kernel fills them.
- The host's own synchronous signals (SEGV, BUS, ILL, FPE, TRAP) stay with
  Dynarmic and `nb-a32`; a crash in `nb-a32` itself is reported and kills.
  One that was sent (`raise`, or a crash handler passing its signal on;
  `si_code` 0 or less) goes to the guest like any other signal. Until
  2026-12-24 it was taken for a fault of `nb-a32`'s own and ended the
  process with a "host signal 11" report (`t_signals` checks it).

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
  `nativeLibraryDir`), in C++ like Dynarmic (decided after Y0: one
  language, and the guest never touches the host's TPIDR_EL0 or stack, so
  `nb-a32` may use the NDK's static libc and libc++, unlike the shim).
  `nb.py build` builds it with the SDK's CMake (`build_a32`).
- **Its own zone** at `0x30_0000_0000` (64 MiB: code, data, the
  per-thread stacks). The guest seccomp filter, inherited across exec, must
  allow syscalls from it: the filter gets a third allowed instruction
  range (SP1 section 1). Translated code itself never makes a syscall, so
  the code caches may lie anywhere.
- The process state (SP1 section 4, version 4) gains `translate32` and
  `a32`, the host path of `nb-a32`. `nb-run run --translate32` sets them
  (the boot leaves a `translate32` marker in the container, which later
  commands follow); the app passes it from its decision (section 3.8,
  card Y7).

### 3.8 When to translate

- `Build.SUPPORTED_32_BIT_ABIS` empty: translate.
- A virtual phone setting **"Translate 32-bit code"**, off by default:
  forces translation on phones with AArch32 (like VPhoneOS's
  `FORCE_32BIT_EMULATION`). It is how translation is developed and tested
  on the F3, and a fallback for phones whose AArch32 support is broken.
- The app no longer refuses 32-bit ROMs on 64-bit-only phones when the
  APK has `nb-a32` (`Vm.canTranslate32`, card Y7): the home screen notes
  that they run translated, the phone check says so, and `VmService`
  passes `--translate32` (`Vm.translate32`). Translation applies only to
  containers whose ROM has 32-bit code.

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
- The commands: `nb.py test a32` (conformance; `t_selfmod` translated only),
  `nb.py test a32bench` (CPU, syscall and ping-pong benchmarks side by
  side), `nb.py guest boot|test --translate32` (with `--gpu` it sets the
  container's setting), `nb.py guest app32test` and `app32bench`
  (`testapps/hello32` in a running guest). Every program on the phone runs
  under `tools/a32-guard.sh`.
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

## 7. Results of Y1–Y6 (2026-12-02)

`nb-a32` is `runtime/nb-a32/src`: `memory.cpp` (arena, guest map with
protections, mmap family, vectors page, `/proc/self/maps`), `elf.cpp`,
`filter.cpp` (the shim's BPF program, run per `SVC`, carried across exec),
`signals.cpp` (section 3.5), `thread.cpp` (threads, robust lists, fork,
exec, the JIT's callbacks), `syscalls.cpp` (section 3.4). Dynarmic changes
are a patch series, `runtime/nb-a32/dynarmic-patches`, applied by
`nb.py build` to the pinned submodule.

- **Differential tests** (`nb.py test a32`, card Y3): `t_files`,
  `t_signals`, `t_threads`, `t_proc` in `runtime/nb-a32/tests`, 110
  checks, built as static armv7 Thumb-2 programs and run natively and under
  `nb-a32` on the F3 (the first three inside the zone filter). The
  outputs are identical. They cover stat64/statfs64/flock64, 64-bit offsets
  in register pairs, `readv`, `getdents64`, `utimes`, time calls, mmap,
  `mremap`, `madvise`, `MAP_FIXED_NOREPLACE`, `brk`, `/proc/self/maps`,
  handlers with siginfo, masks, `sa_mask`, alternate stacks,
  `EINTR`/`SA_RESTART`, `sigsuspend`, `sigwait`, `signalfd`,
  `SA_RESETHAND`, SIGSEGV on null/read-only/`PROT_NONE` with `siglongjmp`,
  pthreads, TLS, contended `ldrex`/`strex`, robust lists, `pthread_kill`,
  200 short threads, `cacheflush`, the kuser helpers, fork/`waitid`/vfork,
  exec of 32-bit and 64-bit programs, `SCM_RIGHTS`, `SO_RCVTIMEO`,
  poll/select/epoll, eventfd, timerfd and POSIX timers, and atomics and a
  futex on memory shared between processes.
- **In a container** (card Y6): with `translate32` set, the 4.4 ROM's
  32-bit `sh` starts under `nb-a32` (the supervisor's first spawn), and the
  translated arm32 loader and shim run it: path translation, a 32-bit
  program through the shim's exec (under `nb-a32`), a 64-bit one (native
  loader), pipes and subshells, `/proc/self/exe` (`tools/guest/a32.sh`).
- Native runs unchanged: `e4` 22/22 on the 4.4 ROM, `VmJobsTest` boots
  phones from the 7.1, 9 and 5.1 ROMs.

Found on the way:

- Dynarmic drops a load whose value is unused (its dead-code pass counts
  memory reads as free of side effects), and with it the fault. ART probes
  its stack that way. Patch 0001 makes reads side effects.
- `lseek`: an arm64 kernel checks overflow against its 64-bit `off_t`, so a
  32-bit caller gets the low word of a large offset, not `EOVERFLOW`.
- `mremap` in place: the arena's own reservation has to go first; moving
  with `MREMAP_FIXED` to the same address is `EINVAL`.
- `__kuser_cmpxchg` has 32 bytes: it ends with a branch to the barrier
  helper, as in the kernel.

Open for Y8: `/proc/<pid>/cmdline` of translated processes shows
`nb-a32`'s arguments (the shim strips them for its own views); ptrace;
ART's null checks end to end.

## 8. Results of Y7 and Y8 (2026-12-02, F3 with translation forced)

- **The app (Y7):** `Vm.translate32` decides (section 3.8), `VmService`
  passes `--translate32`; the setting "Translate 32-bit code" is
  `translate32` in container.json (settings-logs.md); 32-bit ROMs are
  refused only by an APK without `nb-a32`. `nb.py guest boot/test
  --translate32` sets the setting (with `--gpu`) or nb-run's flag.
- **Android 4.4, every process translated:** `e4` 22/22 with software and GPU rendering,
  `installtest` 6/6, `audiotest` 13/13, `keytest` 5/5.
- **Android 7.1, the 32-bit zygote and 32-bit services translated:** `m1`
  55/55, `m2` 13/13, `m3` 26/26, `m4` 17/17, `m5` 10/10; `guest
  app32test` 9/9: `testapps/hello32` (armeabi-v7a only) installs with the
  32-bit ABI, runs in a child of the translated zygote, its native code
  computes, and its GLES2 frames (native code, the GPU renderer) are on the
  guest's screen (`screencap`).

Found on the way:

- `poll`'s infinite-timeout test read the wrong argument: 4.4's init, which
  polls with timeout 0 while it has work, waited forever.
- The binder broker reads guest memory with `process_vm_readv`: for a
  translated process at `A32_ARENA` + the guest address (per pid, from
  `/proc/<pid>/exe`, set at binder open). The shim's `peer_creds` tries the
  arena too; `nb-a32` implements `process_vm_readv/writev`, adding the
  arena when the peer is translated.
- Android renames processes by overwriting their argument strings
  (`setArgV0`): `nb-a32` lays the guest's strings out as the kernel does
  and copies a changed block over its own (on each syscall), so
  `/proc/<pid>/cmdline` shows the new name (closes the Y6 item).
- bionic finds the main thread's stack from `startstack` in
  `/proc/self/stat`: `nb-a32` serves its own, with the guest's stack.
- A 64-bit process starting a 32-bit one (7.1's init) hands `nb-a32` the
  container's filter program (`--filter FD`, `trap::filter_memfd`): the
  32-bit loader does not install it again, and without it `unshare` and
  `execve` reached the kernel.
- Exited threads' Jits (32 MB code cache each) are freed by the next
  `clone` (`reap_threads`), after joining their host threads.
- Diagnostics: `<container>/log/a32.log`, with `nb-a32`'s own crashes
  (host signal, pc for `llvm-addr2line` on `build/a32-cmake/nb-a32`) and
  guest faults that kill; an `a32-trace` file in the container traces every
  syscall, or the numbers it lists (with `ms=N`, only calls that took N ms
  or more; each line gives the call's start and duration, section 9.6). `kill -URG <pid>` (2026-12-04) logs
  each thread's guest registers there (`sample tid N pc ... lr ... sp ...
  r0-r3`), once per signal: the thread that takes it halts the others
  (`HALT_SAMPLE`), and each logs when it next leaves translated code (a
  thread blocked in a call, when the call returns). Repeat it to see where
  a spinning thread loops. Only while the guest has no `SIGURG` handler of
  its own (by default the signal is ignored).
- Memory layout: with the stack limit unlimited at its start (Android 4.4's
  guests, `PROFILE_LEGACY_MMAP`, address-space.md section 3), `nb-a32` places
  mappings from 0x40000000 upwards, as the kernel's legacy layout does;
  otherwise top-down from below the stack.
- A runaway test (an endless loop in the first `/proc/self/stat` code,
  growing memory) panicked the F3's kernel ("System is deadlocked on
  memory"): `nb.py test a32` runs every program under
  `tools/a32-guard.sh`, which kills it at 1 GB, below 1.5 GB of available
  memory, or after the time limit.

**On the F6 (2026-12-03, POCO F6, Android 16, no 32-bit support in the
kernel):** with card Y10's protection on, every suite passes:
`nb.py test a32` (translated runs only: the phone runs no 32-bit code
itself), 4.4 fully translated (`e4` software and GPU 22/22,
`installtest` 6/6, `audiotest` 13/13, `keytest` 5/5), 7.1 with the
32-bit zygote translated (`m1`-`m5`, `app32test` 9/9). hello32's cold start
is 2.8 s (3.85 s on the F3), its per-frame work 7.1 ms (13.5 ms).
- 32-bit bionic sets the `PER_LINUX32` personality at startup and aborts
  when that fails; a kernel without 32-bit support refuses it (`EINVAL`).
  `nb-a32` keeps the personality type itself and passes only the flags to
  the host (syscall 136).
- Android 4.4's bionic does not set `PER_LINUX32`, so its programs saw the
  64-bit `/proc/cpuinfo` (`Features: fp asimd ...`, no `vfp` or `neon`):
  FMOD Ex, the sound library of many games of the time, then refuses to
  start (`System::init` fails; Where's My Water crashed on Play with no
  sound loaded). The 32-bit shim sets `PER_LINUX32` when a guest program
  starts, and the kernel shows it the 32-bit `/proc/cpuinfo`. Under
  `nb-a32` (the F6's kernel cannot) `nb-a32` writes that one itself for a
  `PER_LINUX32` guest, from the host's: a model name line and the 32-bit
  feature names, as `arch/arm64/kernel/cpuinfo.c` would (`t_files` checks
  it, natively and translated). Since 2026-12-23 both ways show an ARMv7
  processor instead of an ARMv8 one (syscalls.md section 4).
- The first 4.4 boot after `guest setup` once had ContactsProvider's
  "column mimetype is not unique": two of its threads filling the new
  database at once, a race in 4.4's own code (seen on real devices) that a
  fast phone makes likelier; later boots were clean.
- The F6 has no root: `app32test` reads the process's host command line as
  the app's user, and `keytest` skips its phone-side checks unless the
  app's display has the focus.

Open: ptrace (`debuggerd` cannot attach to a
translated process: no tombstones); ART's implicit null checks are covered
by the boot (ART relies on them) but not by a dedicated test.

## 9. Speed (card Y9, 2026-12-02, POCO F3)

Measured with `nb.py test a32bench` (static programs, translated inside
the zone filter), `guest script tools/guest/binderbench.sh`-style runs of
`binderThroughputTest`, and `nb.py guest app32bench` (`testapps/hello32`:
cold start by `am start -W`, five runs; frame time with a fixed particle
update per frame). Native is the same 32-bit code on the F3's AArch32.

| | native 32-bit | translated before Y9 | translated after Y9 |
|---|---|---|---|
| CPU benchmark (sieve, CRC-32, qsort, matmul) | 262 ms | 865 ms (3.3×) | 786 ms (3.0×) |
| qsort alone (an indirect call per comparison) | 160 ms | 663 ms | 586 ms |
| `getppid` | 113 ns | 239 ns | 177 ns |
| `write` 1 byte to /dev/null | 165 ns | 302 ns | 242 ns |
| thread / process ping-pong (futex, pipes) | 47 / 22 µs | | 32 / 12 µs (no slower) |
| binder transactions per second (2 workers) | 26 000–30 000 | 4 200–11 000 | 5 100 |
| hello32 cold start | 440 ms | 5 100 ms | 3 750 ms |
| hello32 per-frame work | 6.5 ms | 12.5 ms | 12.9 ms; frames at 60 fps |

Choices:

- **Syscalls inside the JIT callback.** `CallSVC` makes the call at once
  instead of leaving `Run()` and finding the next block again: half the
  overhead of a syscall. Calls that end or replace the thread's context
  (`exit`, `execve`, `clone`, `fork`, `sigreturn`) and any call while a
  signal waits still go through the run loop.
- **Seccomp verdicts cached** per thread for each (number, pc) whose
  evaluation did not read the arguments: the shim's program was a seventh
  of a binder transaction.
- **Code invalidated only where code can be.** Code is fetched only from
  executable pages (as the CPU does; `SIGSEGV` otherwise, tested), so
  `mmap`, `munmap`, `mprotect` and `mremap` invalidate only ranges that were
  executable. Before this, binder's buffer maps threw away every thread's
  translations on every transaction.
- **Fast dispatch** (Dynarmic patch 0002): the arm64 backend had no
  `FastDispatchHint` (a TODO upstream); indirect branches now probe a
  4096-entry table per Jit before returning to the dispatcher (with a halt
  check, so a loop of indirect jumps still sees signals). The register
  allocator's per-instruction consistency check runs in debug builds only.
- **Code cache 128 MB per thread** (was 32): only what is used costs
  memory; zygote keeps more of what preloading translated (cold start
  4.5 s → 3.9 s, zygote 354 → 380 MB resident). 8 MB saved memory (192 MB)
  but started slower (5.1 s).
- Tried and dropped: `Unsafe_InaccurateNaN`, no halt check on memory
  accesses (no measurable gain; precise faults stay); keeping freed memory
  in scudo (no change in kernel time); the vDSO for `clock_gettime` stays
  (`host_clock_gettime`), but the F3's kernel has no fast vDSO clock (150 ns
  natively too).

What remains, and where: a cold start is **translation-bound**. The app's
main thread spends 69% of its time in Dynarmic's compiler and 28% in the
kernel, 3% running translated code; natively it uses 0.05 s of CPU, translated
2.4 s. Each thread translates for itself (a Jit per thread), and an app runs
much code zygote never ran. The next steps, in order of expected gain:

1. One code cache per process, shared by its threads (a Dynarmic change:
   today each `Jit` owns its `AddressSpace`).
2. A persistent translation cache for the system's libraries and boot image
   (translated once per ROM, mapped by every process).
3. A cheaper compile for code that runs once (no IR optimisation passes on
   first translation, re-translation of hot blocks).

Binder: 5 100 transactions per second translated (native 26 000–30 000);
in a transaction's profile the broker's own `sendmsg` work and Dynarmic's
dispatch dominate, the filter and syscall paths no longer do.

Memory: a translated 7.1 guest's 32-bit processes hold about 650 MB
resident (zygote 380 MB, mostly Dynarmic's per-block metadata; idle
processes use no CPU).

Also fixed on the way: Android 7.1's `mediaextractor` sets RLIMIT_AS
(`limitProcessMemory`); passed to the kernel it limited `nb-a32` itself
(`std::bad_alloc`, restarted every few seconds). `nb-a32` now keeps the
guest's limit and applies it to guest mappings (`mmap2`, `brk`, `mremap`;
tested). A development container's `/data` damaged by interrupted boots made
7.1's system_server fail natively too ("No original dex files"); a fresh
`guest setup` fixed it, and translated boots do not cause it.

### 9.1 Cold start, measured again (2026-12-09, F3)

`hello32`'s cold start in a 7.1 guest with its 32-bit side translated
(`guest app32bench`, median of five): 4.2 s before the changes below
(3.75 s on 2026-12-02, before card Y10's protection was on by default).

Profile of the app's process during a cold start (`simpleperf record -a
--call-graph fp`, frames symbolised with the unstripped
`build/a32-cmake/nb-a32`): 58% nb-a32, 34-38% kernel, 4-7% translated
code. The kernel time was memory churn caused by two things in Dynarmic,
not by compiling:

- Each IR block's `Common::Pool` slab (4096 instructions) was larger than
  what scudo serves from its pools: every block mapped one and gave its
  pages back (`madvise`, `clear_page`, `unmap_page_range`), about a third
  of the start.
- `RegAlloc` seeded its spill choice from `std::random_device`, which
  opened, read and closed `/dev/urandom` for every block (6-8%).

Dynarmic patch 0005 keeps up to eight freed slabs per thread and gives
`RegAlloc` a fixed seed. Cold start 4.2 s -> 3.0 s (-28%); kernel time 10%,
translated code 20% of the process. `test a32` passes; `e4` (both modes)
and `m4` translated pass.

What the start still costs: Dynarmic's code generation (register
allocation and emission, ~37% of the process), IR generation (~17%,
decoding plus the optimisation passes), malloc (~10%).

**How much is translated twice.** With a container file `a32-stats`,
nb-a32 counts per thread the instructions it translates for the first time
in the process, those another thread had translated, and its own repeats
(`stats_code_read`; logged at thread exit and, for every thread, on
`kill -URG <pid>`; Dynarmic reads each instruction twice while translating
it, so the raw counts are doubled). In a cold start, without what the app
inherited from zygote: the main thread translated about 91 000
instructions, 2 300 of them already translated by another thread; the
other 14 threads translated about 35 000 new ones and 151 000 that another
thread of the process (or zygote's) had translated. **About 54% of the
start's translation repeats work already done**, because every thread but
the main one starts with an empty cache (the GL thread 86%, RenderThread
half). One code cache per process, which a fork keeps, would remove it.

**No IR optimisation passes (tried, dropped).** Without `GetSetElimination`
and `ConstProp`: cold start 2.94 s against 3.01 s (within the runs'
spread, 2.79-3.16 s), but the CPU benchmark 1 058 ms against 795 ms
(+33%; crc32 and matmul twice as slow) and hello32's work per frame
14.6 ms against 12.5 ms. The passes are a small part of a translation, and
translating hot blocks again later could win back at most that.

### 9.2 One code cache per process (option 2): design (2026-12-09)

Goal: the threads of a process, and the threads of a zygote child, use
one Dynarmic code cache (`A32AddressSpace`), so that what one thread
translated the others run (section 9.1: 54% of a cold start's
translation repeats another thread's). A fork keeps the cache.

What ties a cache to one thread in Dynarmic's arm64 backend, and the
change for each (a Dynarmic patch, 0006, and nb-a32):

1. **The prelude's callback trampolines** embed `conf.callbacks` (nb-a32's
   per-thread `Env`) and `&conf` (the exclusive monitor's
   `processor_id`). The shared cache gets one forwarding `UserCallbacks`
   whose methods call the current thread's `Env` (nb-a32's thread-local
   `self`), and `UserConfig::current_processor` (new, a function) gives
   the exclusive trampolines the thread's processor id. Translation-time
   reads (`MemoryReadCode`, constant memory reads) run on the translating
   thread, so they forward correctly too.
2. **CP15's TLS registers.** nb-a32's coprocessor returns `&t->tpidruro`
   and `&t->tpidrurw`, which Dynarmic compiles in. The registers move into
   `A32JitState` (`coproc_user[4]`, new; `Jit::CoprocUser()`), and a
   coprocessor pointer below 16 means "word n of `coproc_user`": the
   emitter loads or stores it relative to the state register (TLS reads
   stay one load).
3. **Fast dispatch (patch 0002)** has one table per `AddressSpace`, written
   by the dispatcher and read by emitted code; shared, a reader could see
   a torn 16-byte entry. Each `Jit` gets its own table, its address in
   `A32JitState`, which the probe loads; the dispatcher records into the
   running thread's table, under the cache's lock. Invalidation clears
   every registered table by storing only descriptors (8-byte stores), so
   a concurrent reader sees either the old entry or a miss.
4. **Block links** are patched in code other threads may be running. A
   direct link is one `B` or `NOP` (allowed to change while executed); the
   return stack buffer's `ADRP`+`ADD` pair (`MoveToScratch1`) is not, so it
   becomes `LDR` from an 8-byte literal, patched with one store.
5. **The bookkeeping** (`block_entries`, `block_infos`, ...) and emission
   are guarded by one mutex per cache: `GetOrEmit`, invalidation,
   `FastmemCallback`, the reverse lookups.
6. **A full cache** resets its code pointer and overwrites old code, which
   another thread may still be running (even returning from a syscall
   into the middle of a block). Instead, a full cache is retired: a new
   `A32AddressSpace` becomes the process's current one, and each `Jit`
   moves to it at its next run boundary (the retired cache's dispatcher
   halts the thread instead of emitting). The retired one is freed when
   no `Jit` holds it (shared_ptr).
7. **Fork**: nb-a32 holds the cache's lock across `fork`, so that the
   child's copy is consistent.
8. **Invalidation** (nb-a32's `code_write`, `mprotect`, `munmap`, card Y10)
   is applied once, by the thread that causes it, to the shared cache,
   instead of queued to every thread (`HALT_INVAL`).

Order of work: 2 and 4 first (they change nothing about sharing and are
tested alone), then 1, 3, 5 and 6 in Dynarmic, then nb-a32's side (one
cache per process, 7, 8), then `test a32`, `e4` and `m4` translated, the
cold start and the `a32-stats` counts.

### 9.3 One code cache per process: first results (2026-12-09)

Built as in 9.2 (Dynarmic patch 0006, nb-a32's `SharedEnv`, `invalidate_all`,
`sys_fork`), with two lessons on the way:

- A forked child cannot unlock the cache's `std::recursive_mutex`: bionic
  records the owner's tid, and the child's thread has another; the child's
  first translation then waited forever (`t_signals`' fork). The child
  makes the locks anew (`ResetSharedCodeLocksInChild`).
- A new virtual phone's first boot of 7.1 with translation did not
  finish within 16 minutes; its second and later boots pass. Measure and
  bisect on later boots only.

Correct: `test a32`, `e4` and `m4` translated pass. Measured on a new 7.1
phone (`a32-bench-7-1`, the same container for both):

| | per-thread caches (patch 0005) | one cache per process |
|---|---|---|
| hello32 cold start, median of 5 | 2.87 s | 3.53 s |
| instructions translated in the start | ~279 000 | ~125 000 |

The repeats are gone (`a32-stats`: "other threads'" near zero in every
thread), but the start is slower: one lock now serialises all translation,
where the main thread and RenderThread/GLThread used to translate in
parallel on different cores, and the main thread waits for the others.
(Lock waits do not show in a CPU profile: futex 4%, mutex 4%.)

Next, if this is pursued: translate in parallel into one cache. Each
thread emits into its own chunk of the cache's code memory without the
lock (allocating chunks, inserting the block and linking under it); two
threads translating the same block keep the first. Until then the shared
cache is not worth turning on.

Set aside (2026-12-10) for translating ahead (9.4), which gains more with
no locking and no change to how Dynarmic shares code. The patch was not
merged; its design is above.

### 9.4 Translating ahead (2026-12-10)

Zygote's children run much the same code in their first seconds, and a
fork keeps the forking thread's code cache. So:

1. **Recording.** For 10 s after zygote forks it, a child records each
   block its threads translate (Dynarmic patch 0006: the
   `UserCallbacks::BlockTranslated` callback, a lock-free buffer per
   thread). Then it writes the container's `a32-ahead/<process name>`,
   merged with what earlier starts recorded: per entry the thread's role
   (`main`, or its name without digits, as `GLThread 24` and
   `Binder:4711_2` change with every start), the file and offset of the
   block (`/proc/self/maps`: the record survives a reboot and other
   load addresses) and the descriptor's upper half (Thumb, IT state, FPSCR
   mode).
2. **Translating ahead.** When zygote's main thread is about to wait for
   its next request (`ppoll`, or `select` on 4.4, with no timeout) and the
   records changed, the call goes through the run loop, and zygote reads
   the records and translates their blocks (patch 0006's
   `Jit::Precompile`, which never clears a cache) in steps: one record, or
   2 ms of translating, checking its sockets between them, so a request
   waits at most one step. It reads the 16 most recent records (not
   system_server's: zygote forks it once, before this); blocks in files it
   has not mapped executable are skipped. The main threads' blocks go into its own
   Jit, which every child's main thread inherits.
3. **Spares.** For the six roles that the most apps have, and among
   those the most blocks (container file `a32-ahead-spares` for another
   number), zygote makes a spare: a whole
   `Thread` (Env, TLS words, Jit) that no thread runs, and translates that
   role's blocks into it. A child's thread that names itself
   (`prctl(PR_SET_NAME)`, which bionic's and libutils' thread starts and
   ART's do first) and finds a spare for its role takes it: in its run
   loop, under the process lock and with host signals blocked, the spare
   gets the thread's registers, ids, signal state and queued
   invalidations, replaces it in the thread list, and becomes `self`. The
   translated code's pointers into the Env and TLS words are the spare's
   own, so they stay right. Spares get every invalidation zygote makes
   (queued, applied when it translates into one and when a thread takes
   it), and their processor ids stay out of the child's free list.

A container file `a32-no-ahead` turns all of it off.

**Budget.** A translated block costs zygote about 1 KB (3 KB before
9.5), so zygote translates at most 80 000 blocks ahead (about 80 MB; 130 000
since 9.8): the
main threads' first (at most 35 000), then at most 15 000 per spare while the budget
lasts. Without it, Android 4.4 on the F6 (where every process, system
ones too, is a zygote child: 16 records) took about 150 000 blocks, and
the phone's low-memory killer stopped the virtual phone's process.

Measured on `a32-bench-7-1` (7.1, hello32's cold start, median of 6-8;
zygote's resident memory):

| | cold start | 32-bit zygote |
|---|---|---|
| without (`a32-no-ahead`) | 2.85 s | 344 MB |
| main threads only | 2.17 s | 428 MB |
| and 2 spares (RenderThread, GLThread) | 1.83 s | 517 MB |
| and 6 spares | 1.48 s | 564-620 MB |

On the F6 (Android 16, no AArch32), a new phone from `nbox-7-1-arm64`
(2026-12-11, with the budget): 2.47 s without, 1.26 s with (`guest
app32bench`, median of 5).

Zygote translates ahead 80 000 blocks in about 1.9 s of idle time after
boot; reading the records takes 60-70 ms. Translated code cost about
3 KB per block before 9.5, most of it Dynarmic's bookkeeping, so the
spares are where the memory goes. What a start still translates is mostly in
threads it does not wait for: the second and third binder threads,
Profile Saver, JDWP, Signal Catcher.

One lesson on the way: bionic's `sscanf` measures the whole rest of its
input for every call. Called on lines of a 4 MB record in place, reading
it took 15 s, during which zygote answered no request (an app start took
13 s).

### 9.5 Memory per translated block (2026-12-11)

Zygote's heap and resident memory before and after it translated the
same 79 732 blocks ahead (F3, `a32-bench-7-1`; nb-a32 logs both):

| | heap | resident |
|---|---|---|
| before | +182 MB (2.3 KB a block) | +203 MB |
| after Dynarmic patch 0007 | +59 MB (0.74 KB a block) | +81 MB |

The code itself is a small part; the rest was Dynarmic's bookkeeping,
mostly small hash tables, each with its own bucket array. Patch 0007:

- `BlockRangeInformation` (which blocks came from which addresses, for
  invalidation) was an icl `interval_map` of `std::set`s: every overlap
  between blocks split an interval and copied a set, and invalidated
  ranges were never removed (an upstream TODO). It is now an index by
  4 KiB page: each block's first and last address and descriptor, in each
  page it spans, removed when invalidated.
- A block's info no longer keeps its relocations to the prelude (applied
  once, when it is linked); its block links and fastmem patch sites are
  flat vectors (the patch sites sorted by offset, found by binary
  search) instead of `tsl::robin_map`s.
- `block_infos` is a node-based map (the open-addressing one held the
  large info inline in twice as many slots); `block_references` holds a
  vector of referrers per target instead of a hash set, and relinking no
  longer adds an empty entry for every new block.

Every translated process gains, not only zygote: an app's own threads
keep the same bookkeeping for what they translate.

No cost in speed: hello32's cold start with translating ahead, the same
phone and records, seven runs each, 1.54 s with the patch and 1.59 s
without it; the 32-bit zygote holds 328 MB with six spares (564-620 MB
before, 344 MB without translating ahead).

### 9.6 Thread starts: start spares and idle threads (2026-12-13)

hello32's cold start on the F3 (7.1, 32-bit side translated) was 1.48 s
against 0.52 s native, with translating ahead (9.4) on. Its stages,
from ActivityManager's and the app's log lines:

| | translated | native |
|---|---|---|
| `START` to zygote's fork | 211 ms | 34 ms |
| fork to the app's `onCreate` | 595 ms | 80 ms |
| to EGL initialised (RenderThread) | 225 ms | 96 ms |
| to the first frame shown | 284 ms | 326 ms |

The main thread used about 0.27 s of CPU in all, most of it in translated
code: it was waiting. The syscall trace (`a32-trace`, which now gives each
call's start and duration, and with `ms=N` only calls that took N ms or
more) showed what for:

- **Thread starts.** A new thread took 56-89 ms from `clone` to naming
  itself (`prctl(PR_SET_NAME)`), natively well under 1 ms, almost all of
  it Dynarmic translating bionic's and ART's thread start code into the
  thread's empty Jit. A spare (9.4) is only taken when the thread names
  itself, after that code ran. The main thread waits for the first three
  starts in turn (ART's JIT thread pool, Signal Catcher, and one more):
  about 230 ms.
- **Zygote's daemons.** Before every fork zygote stops its four daemon
  threads and starts them again after it (`ZygoteHooks.preFork` and
  `postForkCommon`). The new daemons had new Jits, so each stop and start
  translated the same code again: four waits of 20-35 ms before the fork.

Two changes:

1. **Start spares.** What a thread translates before it first names
   itself is recorded as the role `+start` (`Thread::rec_named`), the same
   code in every thread. Zygote makes six start spares (container file
   `a32-ahead-starts` for another number) with those blocks, at most 6 000
   each, after the main threads' blocks and before the roles' spares. In
   a zygote child, `new_thread` takes a start spare when one is left; the
   thread takes its role's spare when it names itself, as before.
2. **Idle threads.** An exited thread's Jit is kept, up to eight per
   process, and the next new thread takes it (after the start spares in a
   zygote child): zygote's restarted daemons find their code, and so do
   apps' thread pools. Idle and exited threads get invalidations queued as
   spares do (`for_each_idle_thread`). `sys_fork` reaps exited threads
   first, so that zygote's stopped daemons become idle ones before the
   fork. A thread that took a zygote daemon's Jit instead of a start
   spare still waited about 60 ms for its own start code: start spares
   come first.

The budget (9.4) is now 110 000 blocks: the start spares took 13 000 of
it, and with 80 000 the roles' spares were cut short (the JIT thread
pool's to 7 800 of 12 700 recorded blocks, and the main thread waits for
its start). A block costs zygote about 1.1 KB resident since 9.5 (the
budget was set when it cost 3 KB). The 32-bit zygote holds 374-388 MB
(328 MB before).

Result on the F3, hello32's cold start (`guest app32bench`, four runs of
five, fresh guest): medians 930, 956, 939 and 939 ms, from 1 480-1 530 ms.
The stages: fork after 69-92 ms, `onCreate` after another 390-410 ms, EGL
after 210-240 ms, the first frame after 310-380 ms. A new thread reaches
its name in 3-16 ms. `test a32`, `e4` translated and native (4.4, where
every process is translated), and the 7.1 `uitest`, `installtest`,
`audiotest` and `app32test` pass.

On the F6 (Snapdragon SM8635, no AArch32: every 32-bit process is
translated), the same benchmark, three runs of five per boot: medians
1 264, 1 254 and 1 281 ms with 0.2.2; 1 013, 953 and 1 005 ms on the first
boot with this change and 989, 989 and 986 ms on the second, about 22%
less. The steady frame time seemed to go from 17.9 to 18.1-18.3 ms (the
app's own work from 9.1 to 9.7-10.0 ms). It was noise: `app32bench` read one
launch per boot, and one launch varies by about 10% (17.28 to 19.02 ms over
15 launches in one boot, 2026-12-15). It now reports the median of five
launches: 17.90 ms per frame (17.47-18.31), work 8.65 ms, with this change.

What remains: about 57% of the app process's CPU in the start is still
Dynarmic, now spread over threads without a spare or with part of one
(ART's daemons, binder threads, RenderThread), which the main thread
waits for in condition variables (about 320 ms in bionic's
`pthread_cond_wait`). Per-thread code caches are the limit; one code
cache per process (9.2, 9.3) or translated code shared through a file
are the next steps.

Found on the way: the renderer keeps 20-27 MB of GPU memory (the `:vm`
process's `gpumem_mapped`) for every app start, not freed when the app is
stopped. After about twenty starts it held 430 MB, and the F3 (6 GB)
killed the virtual phone (low memory and swap). Under that pressure zygote
is swapped out and starts take 1.3-1.7 s. Not caused by translation: a
renderer leak, fixed the same day (color buffer references of guest
processes that died, `renderer/README.md`, known problems).

### 9.7 Faster translated code (2026-12-22)

Patch 0010 changes the code Dynarmic's arm64 backend makes:

- Guest r0-r14 and NZCV live in host registers across blocks (x4-x15,
  x22-x24, w26), stored to `A32JitState` only around calls into C++ and at
  entry and exit. Results are written straight into them.
- LDREX and STREX are the host's own exclusives in translated code. The
  store succeeds if memory still holds the value the load read, as in QEMU
  (an A-B-A change in between goes unseen). The shared `ExclusiveMonitor`
  is no longer used. The callbacks, for pages that fault, follow the same
  state.
- FPCR is written only when the mode wanted differs from the host's
  current one (`StackLayout::current_fpcr`), not twice per NEON operation.
- Conditional instructions that only set a register are selects, not
  branches.
- VFP loads and stores use floating point registers directly.
- The upper half of the location is stored where it is read, not at every
  link.

`nb.py test a32bench` kernels on the F3, ms, best of 3, same checksums:

| kernel | native | before | after | before/after |
|---|---|---|---|---|
| sieve | 42.6 | 53.8 | 30.7 | 1.8 |
| crc32 | 44.6 | 80.7 | 56.1 | 1.4 |
| qsort | 160.2 | 586.3 | 292.9 | 2.0 |
| matmul | 16.3 | 62.6 | 28.5 | 2.2 |
| atomic | 23.5 | 209.6 | 34.5 | 6.1 |
| mutex | 35.2 | 232.8 | 40.5 | 5.7 |
| vcall | 19.4 | 86.5 | 56.5 | 1.5 |
| branchy | 18.3 | 99.4 | 25.0 | 4.0 |
| copy | 24.3 | 105.6 | 57.8 | 1.8 |
| format | 51.3 | 312.7 | 131.3 | 2.4 |
| hash64 | 32.9 | 50.4 | 33.1 | 1.5 |
| scalarfp | 67.6 | 80.3 | 80.9 | 1.0 |
| vectorfp | 3.8 | 113.8 | 15.5 | 7.3 |

In a guest (7.1, `guest app32bench`, one boot each): the work per frame
went from 14.21 to 10.42 ms and the frame time from 21.40 to 16.83 ms. The
cold start did not change (1087 and 1100 ms): it is spent translating, not
running. That, and indirect calls (`vcall`), are what is left.

Bugs found by the new tests, each compared with the phone's own 32-bit
mode (`t_cond`: random conditional code; `t_fpmode`; `t_excl`):

- The guest's rounding, flush-to-zero and default-NaN modes never reached
  the hardware.
- A register set before a faulting access, and set again later in the
  block, had its old value in the guest's signal handler. (Flags still
  can.)
- An unaligned STREX killed `nb-a32` instead of raising SIGBUS.

And one found on the way: while the phone records a system trace, the C
library in `nb-a32` opened the kernel's `trace_marker`, and the guest's
zygote, which may not stat it, aborted on every start.
`src/no_systrace.cpp` keeps it closed.

### 9.8 Faster app start (2026-12-22)

hello32's cold start on the F3 (7.1, 32-bit side translated; native about
520 ms), median of 12 starts in a guest whose zygote had translated ahead:

| | cold start |
|---|---|
| 9.7 | 1109 ms |
| translating faster | 880-896 ms |
| more code ready in zygote | about 640 ms |

`guest app32bench` (five starts, which do not live long enough to be
recorded) gave 678 ms, and the same frame times as 9.7.

**Translating faster.** Dynarmic patch 0011, and link-time optimisation
(ThinLTO) of all of `nb-a32`. `t_cond`'s output
is unchanged (the registers chosen may differ); translating `t_cond` takes 0.54 s of CPU, from
1.26 s, and zygote's work ahead half as long.

- The register allocator keeps each value's place in the value, and looks
  only at the locations an instruction changed.
- The decoders index their matchers by 12 bits of the instruction. An
  index's list is made when it is first seen.
- The IR verification pass runs in debug builds only.

**More code ready.** One start still translated 13 600 blocks in threads
the main thread waits for or shares its processors with; now about 3 400.

- A start spare also gets the code of the roles that at least half of the
  apps have and that get no spare of their own (Signal Catcher, JDWP,
  ART's daemons): at most 6 000 blocks more.
- A thread that takes its role's spare leaves its first Jit to the idle
  threads (9.6), so the next new thread finds the start code in it.
- `Binder:_` has two spares: an app starts two such threads at once.
- The records name Nestbox's own loader by its file size
  (`@libnb_loader_32.so:<size>`). Its path changes with every update of
  the app, after which none of its blocks were found.
- An entry has a fourth number, its misses: in how many starts a child
  translated the block itself. A block recorded again is one that zygote
  left out over a limit, so the limits now cut by misses. With one app's
  record every block counted the same, and RenderThread's and GLThread's
  15 000 were chosen by address. Records without the number count as 1.

The budget is 130 000 blocks (110 000 before). Zygote's resident memory
grew by 135 MB for the 119 600 blocks of this guest. Its children share
that memory until they write to it.

What remains is a third binder thread, Profile Saver and code in libraries
that zygote does not have open. The fork takes 33-50 ms, mostly
for copying zygote's page tables; the F3's kernel has no transparent huge
pages, which would make them smaller.

On the F6 (no AArch32; 7.1 from `nbox-7-1-arm64`), the same day and guest,
0.4.2's `nb-a32` against this one, records cleared in between:

| | 0.4.2 | 9.8 |
|---|---|---|
| `app32bench` in a new guest, no records yet | 1470 ms | 1041 ms |
| after three recorded starts, two medians of 12 | 738, 754 ms | 421, 427 ms |
| `app32bench` after that | 815 ms | 434 ms |
| frame time, work (then) | 17.64, 5.13 ms | 16.71, 8.12 ms |
| zygote's resident memory for blocks ahead | +102 MB | +120 MB |

(9.6 measured 986-989 ms on the F6 with `app32bench`.)

Tested on the F3: `test a32`, `test a32bench` (same checksums), and
translated `app32test`, `uitest` and `m4` (7.1) and `e4` (4.4). On the F6:
`app32test`, `uitest`, `installtest` and `m4` (7.1). Not with other Android
versions.

### 9.9 Memory of a translated guest (2026-12-25)

A test of 443 games on Android 4.4, all of it translated (F3, 6 GB), lost
about 50 MB of the phone's free memory with every game started, and got it
back only when the guest was restarted; 47 games ran out of it. The guest's
processes held 1380 MB after the boot, `system_server` 434 MB of them. It
has about 60 threads, each with its own Jit (9.2), so each translates the
same framework code again, and learns more of it with each new app. Its
code caches were 74 MB; most of the rest was Dynarmic's bookkeeping,
some 0.7 KB a block.

**Bookkeeping (Dynarmic patch 0012).** One record of 32 bytes for each
block, in a deque in the order of their code, replaces a node-based map of
`EmittedBlockInfo` and a `std::map` from code to location. A block's links
and fastmem accesses take three words each, in one allocation. The list of
the blocks that link to a block needs an allocation only from the second one
on. The hash tables fill to 80% before they grow (50% before), with a hash
that spreads the descriptors.

**Translating ahead has a total.** The budget (9.4, 9.8) held for one pass;
each app's first start changes the records and so begins another, whose new
blocks came on top. Zygote now stops at 160 000 blocks until it restarts.

Eight games, each started once for 13 s and stopped again (MB, the sum of
the guest processes' and the `:vm` process's PSS):

| | before | after |
|---|---|---|
| all processes, after the boot | 1380 | 731 |
| all processes, after eight games | 1690 | 871 |
| `system_server`, after the boot | 434 | 183 |
| `system_server`, after eight games | 523 | 232 |
| the phone's free memory, after eight games | 1413 | 2307 |

`test a32` passes, and `test a32bench` gives the times of 9.7. What is left
of the growth is `system_server` translating the same code in more of its
threads: 4 MB a game. Only one code cache per process (9.2) would end that.

### 9.10 One code cache per process: second version (2026-12-27)

9.9 left one cost: each of a process's threads keeps its own translation of
the same framework code. This is the design of 9.2 (Dynarmic patch 0015)
without what made its first version slow (9.3).

**Generated without the lock.** A thread translates a block and generates its
code into a buffer of its own (1 MB). Only then does it take the cache's
lock, to copy the code into place, link it and register it (`Place`). Two
threads that translate the same block keep the first. If the block's memory
was invalidated since the thread began, the block is thrown away and
translated again. With generation still under the lock, the browser's start
took 3.0-3.3 s; without, 1.3-1.8 s.

**Invalidation.** Other threads may be running the code, so it is never
overwritten: an invalidated block loses its links and its entries in every
thread's dispatch table, then all threads are halted once. It keeps its
fastmem fallbacks, because a thread may still be in it. A full cache is
retired in the same way (9.2, point 6).

**Fork.** nb-a32 holds the cache's locks across `fork`; the child makes them
anew.

**Translating ahead.** Zygote has one list, not one a role: the 120 000
blocks most often missed by any thread of any app. There are no spares and no
idle Jits. With 60 000 blocks, one large app's records pushed small apps'
blocks off the list, and small apps started 100-200 ms later.

`NB_A32_PRIVATE=1` in nb-a32's environment gives each thread its own cache
again, for comparing.

Measured on the F3 with Android 4.4 fully translated. Memory is the sum of
the guest processes' and the `:vm` process's PSS; starts are the sum of six
of the system's apps, over four rounds (the first follows the boot):

| | a cache per thread | one per process |
|---|---|---|
| all processes, after the boot | 780 MB | 540-557 MB |
| all processes, after the app starts | 834 MB | 544-565 MB |
| `system_server`, after the boot | 169 MB | 55 MB |
| `system_server`, after the app starts | 233 MB | 82 MB |
| boot | 23 s | 22-23 s |
| six app starts, first round | 5.5 s | 4.2-4.5 s |
| six app starts, later rounds | 5.3-5.9 s | 5.6-5.9 s |

`test a32bench` gives the same times for both, within 3%. On 7.1, where only
the 32-bit apps are translated, hello32 starts in 1.0-1.4 s (1.4 s before)
and its frame time is the same.

`test a32` passes, with a new test, `t_share`: threads run small functions
while another rewrites them, and the process forks meanwhile. `m4` (7.1) and `app32test`
pass translated; `e4` (4.4) fails only the three checks that need a network.
24 games with native code, one after the other on Android 4.4, ran without a
crash, a hang or a stop for low memory; the phone always had more than 1.7 GB
free. Two of them, run twice with each kind of cache, had the same frame rate
in one and 56 instead of 58 frames a second in the other.

### 9.11 Faster starts (2027-01-01)

Android 4.4 fully translated took about 23 s from "starting guest" to the
home screen's first frame, against 2.7 s native. Most of that was waiting,
not translating:

| | home screen |
|---|---|
| before | 23 s |
| `iptables` answered at once | 7.8 s, or 12.7 s when a wait below was hit |
| no five-second waits | 7.8 s |
| blocks found without the lock | 6.2 s |

**`iptables`.** 4.4's netd runs `iptables` and `ip6tables` some 270 times at
each start, one after the other. The phone's firewall is closed to an app,
so each ends with exit code 3 and the same message. The shim's `execve` now
says that itself (`exec.rs`, `firewall_refused`). Only a command on a table
is answered this way; help, the version, `-w` and mistakes run the program.

**Five-second waits.** system_server connects to netd for two services and,
when refused, sleeps five seconds while the boot waits: see syscalls.md
section 17.

**Blocks found without the lock** (patch 0016). A jump that misses a
thread's own dispatch table (4096 entries) took the shared cache's lock to
look the block up: more than 2 s of processor time in the first 9 s of a
boot. Now it looks in an index first: 262 144 entries by location, 4 MB of
address space, written with the lock and read without. An entry's key is
read before and after its code pointer, and no two blocks share a pointer,
so a reader never takes a mixed entry. A reader fills its thread's table and
then checks the index again, an invalidation clears the index and then the
tables, each with a full barrier between: one of the two sees the other.

Cold starts on 4.4, medians of five: settings 877 to 750 ms, calculator 673
to 628, contacts 813 to 691, browser 1950 to 1436 (native: 303, 259, 319,
364).

**Set aside: translated code kept on disk.** A store of blocks per program,
checked against the guest's memory and relocated when loaded, was correct
(891 037 blocks translated again, none different) but gained 0.3 s of 7.9 s
at the boot, nothing measurable once the lock was gone, and nothing for app
starts on 4.4 or on 7.1 (hello32: 397 ms without, 449 ms with), for 130 MB a
phone. Translating is cheap, about 12 us a block; from Android 7 the linker
loads libraries at new addresses each time, so most stored blocks do not
fit; and Dalvik's JIT writes new code in each process. What does help a
32-bit app's start is the record of 9.4: hello32 on 7.1 takes 1.4 s until a
first start has been recorded, 0.4 s after.

## 10. Code changed without cacheflush (card Y10, 2026-12-02)

Old JITs (Unity's Mono before 2017) write code into writable and
executable memory and run it without `cacheflush`; real CPUs mostly cope,
a translator that keeps its translations does not.

- When `nb-a32` translates code from a page that the guest has **writable
  and executable**, it write-protects that page on the host first
  (`Space::fetch`, before reading the instructions, so no write slips in
  between). Pages that are not writable need nothing: they change only
  through `mmap`/`mprotect`, which invalidate (section 9).
- A guest store to such a page faults in Dynarmic's fastmem access; Dynarmic
  calls `nb-a32`'s memory callback instead (and compiles that access to
  call it from then on), which unprotects the page, drops the code
  translated from it in every thread, and makes the store (`code_write`).
- `nb-a32`'s own writes into guest memory (a syscall's converted result, a
  signal frame) and stores that race with another thread protecting the
  page again fault on the host. Pages are also kept as bits in a bitmap
  (`Space::code_bits`); `nb-a32`'s fault handler (`code_fault`, no locks)
  unprotects a page whose bit is set, queues its `code_write` for the
  thread's run loop (`flush_code_faults`), and returns, so the write is made
  again. The bit is set before a page is protected and cleared after it is
  writable again, so a fault on a protected page always finds it.
- The kernel writing into a protected page (a `read()` into the JIT's
  buffer) fails with `EFAULT`: `nb-a32` then releases every code page and
  makes the call again. A datagram socket would drop its message on that
  failure, so for `read`, `pread64`, `recv` and `recvfrom` the buffer's code
  pages (its first 64 KiB) are released before the call.
- `mmap`, `munmap`, `mprotect` and `mremap` forget the code pages of the
  ranges they change; `mremap` restores write access to pages it moved.
- Invalidation across threads: a `Jit` is changed only by its own thread.
  `invalidate_all` changes the calling thread's directly and queues the
  range for the others with a halt (`HALT_INVAL`); they apply it before they
  run guest code again (before Y10 other threads' Jits were changed while
  they ran).
- Dynarmic's fault handler no longer prints the faults it passes on
  (patch 0003): these are expected now.

**On by default.** At first the fully translated 4.4 ROM did not come up
with the protection on: system_server, then android.process.media died of
SIGSEGV in `nb-a32` itself (`Env::store`'s copy into a page another thread
had just protected again; found once `nb-a32` logged its own crashes to
`a32.log`). With the fault handler above, on the F3: 4.4 fully translated
passes e4 (software and GPU), installtest, audiotest and keytest; 7.1 with
its 32-bit zygote translated passes m1-m5 and app32test. Cost: 4.4 boots in
53.5 s with and without it; hello32's cold start is 3.85 s (3.75 s
without), its per-frame work 13.5 ms (12.9 ms). `NB_A32_SMC=0` or an
`a32-no-smc` file in the container turns it off.

Test: `t_selfmod` (translated only: the CPU does not define the result
without `cacheflush`) rewrites and calls code 2000 times without and with
`cacheflush`, writes data next to code on one page (also from a second
thread while the first keeps running that code), has `nb-a32` write a
`clock_gettime` result into a protected code page, `read()`s code into a
page, and flips W^X. Cost on the F3: a rewrite and a call take 20 µs
without `cacheflush` and 23 µs with it (each retranslates the page's code);
code in read-only executable pages, nearly all code, costs nothing.

## 11. Fixes found by Android 11 and old games (2026-12-11)

- **ARMv6 barriers.** `mcr p15, 0, rX, c7, c10, 5` (DMB), `c10, 4` (DSB)
  and `c5, 4` (ISB) were no-op callbacks. They issue `dmb ish` now: code
  built for ARMv6, and Mono in old Unity games (Temple Run's `libmono.so`
  has 14 and no `dmb`), orders memory with them, and on an 8-core phone
  other cores saw its accesses out of order. Dynarmic emits real barriers
  for `dmb` and `dsb` themselves.
- **Thumb LDM/STM with one register** (patch 0008). UNPREDICTABLE in the
  architecture, executed as one transfer by cores; Android 11's ART
  `boot.oat` uses `pop.w {lr}`, and the 32-bit zygote died of SIGILL.
- **ARMv8 load-acquire in Thumb** (patch 0009, 2026-12-13). Dynarmic's
  Thumb decoder had `LDA` and `STL` only; `LDAB`, `LDAH`, `LDAEX`,
  `LDAEXB`, `LDAEXH`, `LDAEXD` and their `STL` forms raised an undefined
  instruction. Nestbox's ROMs build their 32-bit side for ARMv7
  (rom-build.md section 11), but third-party code built for ARMv8 AArch32
  stopped on them. Now translated as the Thumb exclusives with ordered
  accesses; `tests/t_acqrel.c` (built for ARMv8) checks each form and a
  four-thread counter against a native run.
- **SWP is atomic** (patch 0013, 2026-12-25). Dynarmic translated ARMv5's
  `SWP` and `SWPB` as a load and a store ("TODO (HACK): Implement bus locking
  here"). Game engines of that time build their locks on it (0 free, 1 taken,
  2 taken with waiters), and two threads swapping at once could lose the
  mark or the wake-up: every thread then slept for ever, seconds or
  minutes after the start. Now an exclusive load and store between
  full barriers, as in the kernel's emulation; when the store fails, the
  block runs the instruction again.
  `tests/t_swp.c` (locks and tokens passed between threads and processes,
  the results of a real CPU, faults) hung before and passes now.
- **Fault reports.** A fatal guest fault's report in `a32.log` gives the
  instruction words at pc and the mapping it is in, with the file offset.
- **Thumb CRC32** (patch 0014, 2026-12-27). Dynarmic translated ARMv8's
  `CRC32{B,H,W}` and `CRC32C{B,H,W}` only in ARM encoding; the Thumb
  encodings (`11111010110Cnnnn1111dddd10zzmmmm`) fell through as an
  unknown instruction. Android 9's `libhwui.so` is built for ARMv8 and
  uses `crc32w` in Thumb inside its glyph cache; the 32-bit
  `zygote_secondary` died of SIGILL at `libhwui.so+0x14ebb4`
  on every start, so Android 9 never finished booting on a 64-bit-only
  phone. The Thumb encoding now reuses the ARM translator. `t_crc32`
  (ARMv8, Thumb) checks byte, halfword and word forms against reference
  CRCs: 14/14 under nb-a32, and Android 9 boots to the launcher with
  ANGLE on the Redmi K70 Ultra.
- **Temple Run on the Poco F6** (fixed 2026-12-12). Its title screen data
  failed to inflate (`Inflate Error: invalid distance code`, or a crash) in about a
  third of the starts on the F6's main (own 4.4 ROM, translated), with
  translate-ahead and without, with patch 0007 and without, and with the
  barrier fix too; never in 5 starts with the guest pinned to one CPU.
  The cause was a race in Unity itself (section 12).

## 12. Apps' own races: quirks (2026-12-12)

Temple Run (Unity 3.x) stayed on its title screen in about one start in
four on the F3 and the F6, translated on multi-core phones, never
natively. Not a translation error: a race in libunity's file reader.
`asyncProcessor` reads a request's data, sets `req->buf = 0` ("done") and
`req->result`, and only then takes the queue's lock, removes the request
and signals its condition variable. The waiter (`UnityPreload`'s zip
inflater) returns as soon as it sees `buf == 0`, without the lock, queues
its next read in the same request at once, and waits on the same
condition variable once, with no loop. The signal for the read just done
then wakes it for the new one: it takes `result` -1 for a failure, seeks
back to the start of the zip entry and feeds it to its half-done
inflater (`Inflate Error: invalid distance code`, forever). Natively the
reader gets from `buf = 0` to the signal long before the waiter is back;
translated, the two threads' speeds differ from native ones and the
waiter can win.

Found with probes: `nb-a32` translated two instructions of the inflater
(its restart path and its error path) as `udf`, logged the reader's
state and emulated them. Clean starts take the restart path once per zip
entry (its first read), failing ones a second time with the read still
in flight; a futex trace showed the stale signal waking that wait.
Swapping only the two stores (result first) did not help (3 of 14 starts
failed).

`quirks.cpp` translates guest code differently from what memory holds,
matched on exact instruction words; memory, and the app's view of its own
code, stay as they are. The Unity quirk moves `buf = 0` after the lock
(five instructions reordered, the `bl` retargeted), so the waiter sees
"done" only once the signal is past, and its next request waits for the
lock. `a32.log` notes it once per process. F3, 4.4 ROM translated: 0
failures in 33 starts (was about one in four); F6 main: 0 in 8 (was
about four in ten).

**Marmalade (Airplay SDK), 2026-12-25.** One of its games crashed in about
one start in ten (4 of 35) on the F3, translated; never in 45 native starts.
The games run on a stack of their own, and a call into the system moves to
the thread's own stack first. The fast version of that takes the stack from
three globals, which every thread overwrites with its own values, one after
the other and without a lock. Two threads at once leave a mixed set, and one
then runs on the other's stack. The engine's slow version looks the values up
per thread, and the fast one falls back to it when `sp` is not within the
globals' range. The quirk makes that branch unconditional (`poplo`, `blo` to
`pop`, `b`), so nothing reads the globals. The function is found by its 13
instructions, with any literal offsets and branch targets; four of about 900
games looked at have it.

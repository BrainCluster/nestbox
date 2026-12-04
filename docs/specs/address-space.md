# SP1 — Address space, loader hand-off and process state

Status: implemented in M1 (`nb-shim/src/boot.rs`, `exec.rs`). Informed by spikes S1 and S2.
Sections 3, 4, 6 and 7 were revised during implementation; the text below is current.

## 1. One binary per ABI

The loader and the shim are **one static, non-PIE executable per ABI**:

| ABI | File in `nativeLibraryDir` | Link base | Reserved zone |
|---|---|---|---|
| arm64 | `libnb_loader.so` | `0x20_0000_0000` | `[0x20_0000_0000, 0x20_0100_0000)` (16 MiB) |
| arm32 | `libnb_loader_32.so` | `0xBF00_0000` | `[0xBF00_0000, 0xC000_0000)` (16 MiB) |

`nb-shim` is a `no_std` library crate linked into the `nb-loader` binary.

Why: the kernel maps a non-PIE executable at its link address on every
`execve`, so the shim's code is at the same address in every guest process
without any mapping step. The seccomp filter's allowed instruction-pointer
range is the zone.

Why these addresses: on arm64 everything below 4 GiB is left free because ART
places its heap (`0x12C0_0000`) and boot image (`0x7000_0000`) there, and the
zone is far from the PIE base (≈`0x55_5555_5000`) and the top-down mmap area.
`0x20_0000_0000` is valid with 39-bit and 48-bit user address spaces. On arm32
(compat task on a 64-bit kernel) `0xBF00_0000` is above ART's fixed mappings
and the PIE base (≈`0xAAAA_A000`) and below the top-down mmap area.

Build: `nb-loader/build.rs` passes `-Wl,--image-base=<link base>` and the
existing `-nostdlib -nostartfiles -static -no-pie`.

## 2. Zone layout (offsets from the link base)

| Offset | Size | Content | Protection |
|---|---|---|---|
| `0x00_0000` | up to 4 MiB | loader + shim text, rodata, data, bss (from the ELF) | as linked |
| `0x40_0000` | 64 KiB | **entry table** (section 6) | R |
| `0x80_0000` | 1 MiB | **process state** (section 4) | RW |
| `0x90_0000` | 20 KiB | **statistics**: `<sock_dir>/stats` mapped shared (`nb_abi::Stats`) | RW, shared |
| `0x90_5000` | rest | reserved | unmapped |

The loader maps the entry table (card R4) and the statistics page before
the guest runs. The statistics are the whole container's: per ABI and
syscall number, how many calls reached the shim through a trap and how
many through the entry table, added to atomically by every process;
`nb-run run --boot` zeroes the file, `nb.py guest stats` reads it.

Areas other than the ELF image are mapped by the loader with
`MAP_FIXED_NOREPLACE | MAP_PRIVATE | MAP_ANONYMOUS` before anything else. If
any mapping fails, the loader writes a message to fd 2 and exits with 126.

The guest must not be able to map over or unmap the zone: `mmap` with
`MAP_FIXED`, `munmap`, `mremap` and `mprotect` whose range intersects the zone
return `ENOMEM` (see SP2).

## 3. Exec convention

Every guest `execve`, and the supervisor's initial spawn, runs:

```
execve(<loader for the target ABI>,
       argv = [ loader_path, "<fd>:<guest_exe_path>", guest_argv0, guest_argv1, ... ],
       envp = guest_envp)
```

- `guest_exe_path` is a guest-namespace absolute path with symlinks resolved
  (it becomes `/proc/self/exe`).
- `<fd>` is the decimal number of an inherited, non-CLOEXEC memfd holding the
  process state (section 4). The loader reads it into the state area and
  closes it. The environment is passed through untouched.
- With fewer than three arguments, a malformed second argument, or a state
  whose magic/version is wrong, the loader exits with 126. It never runs a
  guest without state.

The fd travels in `argv[1]` rather than the environment so that the loader can
drop exactly two words from the initial stack (section 6).

Memory layout of Android 4.4 and older (`PROFILE_LEGACY_MMAP`, set for ROMs
below API 21): a native 32-bit guest program gets the kernel's legacy,
bottom-up layout, its mappings from about 0x40000000 upwards, as the phones of
its time had. A 64-bit kernel otherwise gives a 32-bit process the top-down
layout, every mapping above 0xbf000000, and old code that takes addresses for
signed numbers breaks: Unity 3's embedded linker (Temple Run, 2012) refuses
any library at 0x80000000 or above ("no vspace available"). The kernel picks
the layout at `execve` from the stack limit, so the exec that starts the
loader (the shim's `execve`, `nb-run`'s first spawn) raises the soft
`RLIMIT_STACK` to unlimited (the hard limit an app gets) and the loader sets
it back to 8 MiB right after loading state (`LEGACY_STACK_LIMIT`). nb-a32,
which lays out its translated guest's memory itself, follows the same rule:
with the stack limit unlimited at its start, it places mappings from
0x40000000 upwards (`Space::bottom_up`).

The loader then:

1. Maps the zone areas, loads state.
2. Installs the `SIGSYS` handler. Installs the seccomp filter **only if
   `state.filter_installed == 0`**, then sets it to 1. (Filters survive
   `execve`; the handler does not.)
3. Translates `guest_exe_path` (SP3) and opens it. Scripts and the choice of
   loader by ELF class are resolved before the real `execve`, by the shim's
   `execve` handler (section 7); the loader itself only accepts an ELF file
   of its own class.
4. Maps the guest ELF and, if it has `PT_INTERP`, the interpreter (path is a
   guest path, translated). Mapping rules in section 5.
5. Adjusts the initial stack (section 6) and jumps to the interpreter's entry,
   or the program's entry if there is no interpreter, with all general
   registers zero except the stack pointer.

## 4. Process state

A single `#[repr(C)]` struct `ProcState` at zone offset `0x80_0000`, defined
in `nb-abi`. It is private anonymous memory, so `fork` gives the child its own
copy. On `execve` the shim copies the first `state.used_len` bytes into a new
memfd and passes it as `NB_FD`.

```
struct ProcState {
    magic: u32,              // 0x4E42_5354 "NBST"
    version: u32,            // 2 (2: display, card K8)
    used_len: u32,           // bytes to carry across exec
    filter_installed: u32,
    // --- container configuration, written once by the supervisor ---
    root: PathBuf256,        // host path of the container root directory, no trailing slash
    links: PathBuf256,       // host path of the hard-link store (SP3)
    loader64: PathBuf256,    // host path of libnb_loader.so
    loader32: PathBuf256,    // host path of libnb_loader_32.so
    sock_dir: PathBuf256,    // host directory with supervisor sockets
    init_pid: i32,           // host pid of the container's init (SP2: getpid)
    profile: u32,            // ROM profile bit flags (legacy devices etc.)
    display: Display,        // width, height, dpi, pad: u32 each (display-input.md section 10)
    n_bindings: u32,
    bindings: [Binding; 32], // SP3
    n_devices: u32,
    devices: [Device; 64],   // SP2 devices
    // --- per-process, mutable ---
    creds: Creds,            // ruid euid suid fsuid, rgid egid sgid fsgid, ngroups, groups[64],
                             // securebits, cap_effective cap_permitted cap_inheritable cap_bounding
    umask: u32,
    sig: SigState,           // guest view of SIGSYS disposition (SP2)
    cwd: PathBuf4096,        // reserved, unused (see below)
    exe: PathBuf4096,        // guest-namespace path of the running program
    counters: [u64; 16],     // trap counters for diagnostics
}
```

Version 1 as implemented in `nb-abi` omits `n_devices`/`devices`, the brk
arena fields and `binder_fds`; they are added, with a version bump, by the M2
cards that need them.

The working directory is deliberately **not** cached. A `vfork` child shares
its parent's memory, so a cached value would be corrupted by the child's
`chdir`. The shim reads `/proc/self/cwd` when it needs it. For the same
reason the `execve` handler never modifies the live state: it writes the
state to the memfd and patches the `exe` field in the copy.

`PathBufN` is `{ len: u16, bytes: [u8; N] }`, not NUL-terminated in storage.
The struct uses only fixed-width fields, so its layout is identical on arm and
arm64 and a 64-bit process can hand it to the 32-bit loader unchanged.

Per-thread data: none. The shim uses no TLS and no shared scratch memory.
Path buffers live on the handler's stack (a pool shared between threads would
leak slots across `fork`). Budget: 32 KiB of stack per trapped call.

## 5. Mapping guest ELF files

- `PT_LOAD` segments are mapped `MAP_PRIVATE` straight from the file with the
  segment's protections (spike S1: allowed from app data). bss beyond the file
  is zeroed and extended with anonymous pages.
- PIE (`ET_DYN`) programs: base chosen by a hint-less `mmap` of the total span
  with `PROT_NONE`, then segments mapped over it with `MAP_FIXED`.
- Non-PIE (`ET_EXEC`): mapped at the linked address with
  `MAP_FIXED_NOREPLACE`; failure is `ENOEXEC`.
- Interpreter: always treated as `ET_DYN`.
- `state.profile & ANON_COPY` selects the fallback: `pread` each segment into
  anonymous memory, then `mprotect`. Used on hosts that refuse executable file
  mappings or have a page size larger than the segment alignment.
- `PT_GNU_STACK` is ignored; the stack keeps the kernel's protections.

## 6. Initial stack, auxv and the entry table

The loader reuses the kernel's initial stack in place. It drops `argv[0]`
and `argv[1]` by moving the stack pointer up two words and writing
`argc - 2` there. Two words keep the 16-byte (arm64) and 8-byte (arm32)
stack alignment. Nothing is copied.

Auxiliary vector: the kernel's entries are overwritten in place:

| Tag | Value |
|---|---|
| `AT_PHDR`, `AT_PHENT`, `AT_PHNUM`, `AT_ENTRY` | of the guest program |
| `AT_BASE` | interpreter load base, or 0 |
| `AT_EXECFN` | pointer to `guest_exe_path` string |
| `AT_UID`, `AT_EUID`, `AT_GID`, `AT_EGID` | from `state.creds` |
| `AT_SECURE` | 0 |
| `AT_FLAGS` | `0x6E62`. Marks a Nestbox process; entries cannot be added in place, and Linux always passes 0 here |
| everything else (`AT_RANDOM`, `AT_HWCAP*`, `AT_PLATFORM`, `AT_PAGESZ`, `AT_CLKTCK`, `AT_SYSINFO_EHDR`, ...) | unchanged |

The vDSO stays mapped, so `clock_gettime` and friends never enter the kernel
through a trapped path.

Entry table at zone offset `0x40_0000` (read-only after start):

```
struct EntryTable {
    magic: u32,      // 0x4E42_4554 "NBET"
    version: u32,    // 1
    count: u32,
    _pad: u32,
    // extern "C" fn(nr: usize, args: *const [usize; 6]) -> isize   (returns -errno on failure)
    syscall: usize,
}
```

`syscall` enters the same dispatcher as the `SIGSYS` handler, on a stack
from the same pool, with no signal frame. Patched guest libraries (cards
R4, R5; rom-build.md section 6) call it instead of trapping; Nestbox's own
libc finds the table by probing its address with `mincore` and checking
`magic`. More entries may be appended; `count` tells the guest how many
exist.

## 7. Scripts

Handled by the shim's `execve` handler before the real `execve`. If the file
starts with `#!`, the first line (within the first 256 bytes) is split into
interpreter and at most one argument (rest of the line, trimmed). The handler
continues with `guest_exe_path = interpreter` and
`argv = [interpreter, arg?, original_path, original argv[1..]]`. The
interpreter must be an absolute path. Nesting limit 4, then `ELOOP`.

The supervisor's initial spawn does not go through that handler, so the
container's first program must be an ELF file.

## 8. Errors before the guest runs

When called from the shim's `execve` handler, failures that can be detected
before the real `execve` (file missing, not executable, bad format) are
checked by the shim and returned to the guest as the usual `errno`. Failures
inside the loader after the real `execve` cannot be reported that way; the
loader prints `nb-loader: <reason>` on fd 2 and exits with 126 (cannot
execute) or 127 (not found).

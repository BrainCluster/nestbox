# SP5 — Binder wire format and the shim ↔ broker protocol

Status: implemented for the Android 7.1 guest (2026-11-25).
Code: `runtime/nb-abi/src/bipc.rs`, `runtime/nb-binder/src/wire.rs`,
`runtime/nb-shim/src/binder.rs`, `runtime/nb-supervisor/src/broker.rs`.
Behaviour of the driver itself is SP6 (`binder-semantics.md`).

## 1. Scope

The guest's `libbinder` and `servicemanager` are unmodified. They talk to
what they believe is the kernel's binder driver through `open`, `mmap`,
`ioctl` and `poll` on `/dev/binder`. This document fixes:

- the kernel ABI we present (sections 2 and 3),
- how the three parts on our side share the work (section 4),
- the messages between the shim and the broker (section 5).

Only **protocol version 8** is implemented: 64-bit pointers and sizes in every
structure. An arm64 Android image uses it for its 32-bit processes too
(`TARGET_USES_64_BIT_BINDER`). Protocol 7 (32-bit structures) is needed only
for a 32-bit-only ROM and is not written. Only `/dev/binder` exists;
`hwbinder` and `vndbinder` (Android 8+) are future contexts.

All integers are little-endian.

## 2. The ABI presented to the guest

### 2.1 ioctls

| Request | Value | Argument | Handled by |
|---|---|---|---|
| `BINDER_WRITE_READ` | `0xc0306201` | `struct binder_write_read *` | broker |
| `BINDER_SET_IDLE_TIMEOUT` | `0x40086203` | ignored | shim, returns 0 |
| `BINDER_SET_MAX_THREADS` | `0x40046205` | `u32 *` | broker |
| `BINDER_SET_IDLE_PRIORITY` | `0x40046206` | ignored | shim, returns 0 |
| `BINDER_SET_CONTEXT_MGR` | `0x40046207` | ignored | broker |
| `BINDER_THREAD_EXIT` | `0x40046208` | ignored | broker |
| `BINDER_VERSION` | `0xc0046209` | `i32 *`, receives 8 | shim |

`struct binder_write_read` is six `u64`: `write_size`, `write_consumed`,
`write_buffer`, `read_size`, `read_consumed`, `read_buffer`. Processing starts
at `write_buffer + write_consumed` and appends at `read_buffer +
read_consumed`; both `consumed` fields are updated on return, also when the
call returns an error (`EINTR` in particular).

### 2.2 Commands

Each command is a `u32` followed by its argument. Bits 16–29 of the value are
the argument's size, which is how the code skips over commands.

Written by a process (`BC_*`):

| Command | Value | Argument |
|---|---|---|
| `BC_TRANSACTION` | `0x40406300` | `binder_transaction_data` |
| `BC_REPLY` | `0x40406301` | `binder_transaction_data` |
| `BC_FREE_BUFFER` | `0x40086303` | `u64` buffer address |
| `BC_INCREFS`, `BC_ACQUIRE`, `BC_RELEASE`, `BC_DECREFS` | `0x40046304` … `07` | `u32` handle |
| `BC_INCREFS_DONE`, `BC_ACQUIRE_DONE` | `0x40106308`, `09` | `u64` ptr, `u64` cookie |
| `BC_REGISTER_LOOPER`, `BC_ENTER_LOOPER`, `BC_EXIT_LOOPER` | `0x630b`, `0c`, `0d` | none |
| `BC_REQUEST_DEATH_NOTIFICATION`, `BC_CLEAR_DEATH_NOTIFICATION` | `0x400c630e`, `0f` | `u32` handle, `u64` cookie (packed, 12 bytes) |
| `BC_DEAD_BINDER_DONE` | `0x40086310` | `u64` cookie |
| `BC_ACQUIRE_RESULT`, `BC_ATTEMPT_ACQUIRE` | `0x40046302`, `0x4008630a` | rejected with `EINVAL`, as in the kernel |

Read by a process (`BR_*`):

| Command | Value | Argument |
|---|---|---|
| `BR_ERROR` | `0x80047200` | `i32` (never sent) |
| `BR_OK` | `0x7201` | none (never sent) |
| `BR_TRANSACTION`, `BR_REPLY` | `0x80407202`, `03` | `binder_transaction_data` |
| `BR_DEAD_REPLY` | `0x7205` | none |
| `BR_TRANSACTION_COMPLETE` | `0x7206` | none |
| `BR_INCREFS`, `BR_ACQUIRE`, `BR_RELEASE`, `BR_DECREFS` | `0x80107207` … `0a` | `u64` ptr, `u64` cookie |
| `BR_NOOP` | `0x720c` | none |
| `BR_SPAWN_LOOPER` | `0x720d` | none |
| `BR_DEAD_BINDER`, `BR_CLEAR_DEATH_NOTIFICATION_DONE` | `0x8008720f`, `0x80087210` | `u64` cookie |
| `BR_FAILED_REPLY` | `0x7211` | none |

### 2.3 `binder_transaction_data` (64 bytes)

| Offset | Field | Notes |
|---|---|---|
| 0 | `target` | `u32` handle when written; `u64` object pointer when read |
| 8 | `cookie` | object cookie when read |
| 16 | `code` | passed through |
| 20 | `flags` | `TF_ONE_WAY` 0x01, `TF_ACCEPT_FDS` 0x10; passed through |
| 24 | `sender_pid` | filled on read; 0 for one-way calls and replies. Guest pids are host pids |
| 28 | `sender_euid` | filled on read with the sender's **guest** effective uid |
| 32 | `data_size` | |
| 40 | `offsets_size` | multiple of 8 |
| 48 | `data.ptr.buffer` | sender's memory when written; receive buffer when read |
| 56 | `data.ptr.offsets` | array of `u64` offsets into the data, one per object |

### 2.4 Objects (`flat_binder_object`, 24 bytes)

`u32 type`, `u32 flags`, `u64 binder | handle`, `u64 cookie`.

| Type | Value | Becomes, for the receiver |
|---|---|---|
| `BINDER_TYPE_BINDER` | `0x73622a85` | `HANDLE` with the receiver's handle for the object; cookie 0 |
| `BINDER_TYPE_WEAK_BINDER` | `0x77622a85` | `WEAK_HANDLE`, likewise |
| `BINDER_TYPE_HANDLE` | `0x73682a85` | `BINDER` with pointer and cookie if the receiver owns the object, else `HANDLE` with the receiver's handle |
| `BINDER_TYPE_WEAK_HANDLE` | `0x77682a85` | likewise, weak |
| `BINDER_TYPE_FD` | `0x66642a85` | same type; the handle field holds a new descriptor in the receiver (close-on-exec) |

`FLAT_BINDER_FLAG_ACCEPTS_FDS` (0x100) in the flags of a `BINDER` object,
when the object is first seen, decides whether calls to it may carry
descriptors. Offsets must be 4-byte aligned, ascending and non-overlapping;
anything else fails the transaction.

## 3. The receive buffer

A process maps `/dev/binder` once, read-only (`libbinder`: 1 MiB minus two
pages; `servicemanager`: 128 KiB). Incoming transaction data appears there
and `BR_TRANSACTION` / `BR_REPLY` point into it. The process returns each
buffer with `BC_FREE_BUFFER`. The size is clamped to 4 MiB, as in the kernel.
A second mapping (in the kernel `EBUSY`, but there each `open` has its own)
succeeds and is not used: section 5.1. Half of the buffer is the limit for data
of one-way calls that have not been freed yet.

## 4. Division of work

```
guest process                         supervisor (nb-run --boot)
┌──────────────────────────┐         ┌───────────────────────────────┐
│ libbinder                │         │ broker.rs: epoll loop, sockets │
│   ioctl / mmap / poll    │         │ nb-binder: driver state machine│
│ shim binder.rs (trapped) │◄───────►│ per process: memfd + eventfd   │
└──────────────────────────┘ sockets └───────────────────────────────┘
```

- **Shim.** Knows nothing about binder beyond the ioctl numbers. It forwards
  the `binder_write_read` header and copies the answer back.
- **Broker.** Reads the write buffer and the transaction payload out of the
  sender with `process_vm_readv`, runs the state machine, and writes the
  payload into the receiver's buffer. One thread; every decision is made
  here, so there is no shared state to lock.
- **Receive buffer.** A memfd created by the broker (always 4 MiB, sparse).
  The broker maps it read-write; the guest's `mmap` maps the same file
  read-only. A payload therefore travels with one copy, as in the kernel.
- **Binder descriptor.** What the guest holds is an eventfd, also created by
  the broker, which keeps it readable exactly while the process has work that
  no thread is waiting to read (SP6 section 7). That makes `poll`, `select`
  and `epoll` work without trapping them.

What the shim traps (SP2 section 14):

| Call | Condition in the seccomp filter | Action |
|---|---|---|
| `openat` | always (path calls) | path `/dev/binder` → section 5.1 |
| `ioctl` | request is one of section 2.1 | section 5.3, if this process has binder open; else passed to the kernel |
| `mmap` / `mmap2` | protection is exactly `PROT_READ` | if the descriptor has the device and inode number of the process's binder eventfd: map the receive buffer instead (section 5.2). Everything else is passed through unchanged |

All eventfds share one inode, so the test cannot tell the binder descriptor
from another eventfd. No other eventfd can be mapped at all, so nothing is
misdirected.

`process_vm_readv` between two processes of the app needs no privilege: same
uid, and the SELinux policy lets an app trace its own processes. A guest
process that makes itself non-dumpable (`prctl(PR_SET_DUMPABLE, 0)`) could not
send transactions; none does so far.

## 5. Shim ↔ broker protocol

Transport: `SOCK_SEQPACKET` unix sockets connected to `<run>/binder`
(`ProcState.sock_dir`). Every request is one `Req`; every answer starts with
one `Resp` and may carry descriptors as `SCM_RIGHTS`.

```
Req  (56 bytes): u32 op, i32 pid, i32 tid, u32 euid, u64 a[5]
Resp (24 bytes): i32 status, u32 nfix, u64 write_consumed, u32 read_len, u32 pad
                 then nfix × u32, then read_len bytes
```

`status` is 0, a negative errno (the ioctl's result), or `ST_NEED_FDS` (1).
The broker trusts `pid`, `tid` and `euid`: the shim is not a security
boundary towards the guest (PLAN, threat model).

Connections:

- **Process connection.** Opened by a process's first `open("/dev/binder")`.
  Carries `OP_OPEN` and nothing else. When it closes, the process is dead as
  far as binder is concerned (SP6 section 6).
- **Thread connections.** One per thread that issues a binder ioctl, created
  on the thread's first one. The first request on a new connection binds it
  to `(pid, tid)`. Answers to a thread's requests, including a read that
  completes minutes later, arrive on its own connection, so no demultiplexing
  is needed in the guest. When it closes, the thread has exited.

The shim keeps its sockets, the memfd and the eventfd at descriptor numbers
≥ 1000 with close-on-exec, and finds a thread's connection in a fixed table
of 1024 slots keyed by tid.

### 5.1 `OP_OPEN` (1)

Request on a fresh connection. Answer: `status` 0 and two descriptors, the
receive buffer memfd and the eventfd, in that order. The guest's `open`
returns a duplicate of the eventfd (close-on-exec if `O_CLOEXEC` was given).

A process has one binder context. A second `open` returns another duplicate
of the same eventfd and shares the first context (the kernel would create an
independent one). Android 12's `media.swcodec` has `libhidlbase` in two
linker namespaces, and each copy opens and maps `/dev/hwbinder`: the second
gets a mapping of its own, which it only unmaps, while buffers keep pointing
into the first. After `fork` the child's
copy of the shim state is invalid; the child's first `open` discards it and
opens a new context. Binder ioctls in a child that did not open the device
itself are passed to the kernel and fail there.

A pid that sends `OP_OPEN` while the broker still has a context for it (it
exec'ed) gets a new one; the old one is released first.

### 5.2 `OP_MAP` (2)

`a = [address, size]`, sent on the thread connection after the shim mapped
the receive buffer at the address the kernel chose. Answer: `status`
(`-EBUSY` if already mapped; the shim sends it for the first mapping only). The shim also maps the buffer read-write for
itself (section 5.3, descriptors).

### 5.3 `OP_WR` (3) — `BINDER_WRITE_READ`

`a = [write_buffer, write_size, write_consumed, read_size, read_consumed]`.

1. The broker reads `write_size - write_consumed` bytes (at most 1 MiB) from
   the sender's memory.
2. It scans the commands for transactions containing `BINDER_TYPE_FD`
   objects. If there are any it answers `ST_NEED_FDS` with the sender's
   descriptor numbers in the `nfix` values and waits for `OP_FDS` (5), which
   carries those descriptors as `SCM_RIGHTS` in the same order. If the shim
   cannot send them (`a[0] != 0`) the affected transactions fail with
   `BR_FAILED_REPLY`.
3. It runs the write and then the read (SP6). The final answer is sent as
   soon as there is something to read, or immediately when `read_size` is 0
   or the write failed.

Final answer: `status`; `write_consumed` (always valid); `read_len` bytes to
append to the read buffer (at most 4096 per call; `libbinder` asks for 256).
If the read delivered a transaction with descriptors, they come as
`SCM_RIGHTS` and value `i` of the `nfix` list is the offset in the receive
buffer where descriptor `i`'s number must be stored. The shim does that
through its own writable mapping. At most 250 descriptors per transaction.

### 5.4 `OP_CANCEL` (4) — signals

If the shim's wait for the final answer is interrupted (`recvmsg` returns
`EINTR`, i.e. a guest signal handler without `SA_RESTART` ran), it sends
`OP_CANCEL` once and waits again. The broker answers the pending `OP_WR` with
`-EINTR` and the already-updated `write_consumed`, unless the real answer was
sent first, in which case `OP_CANCEL` is ignored. Either way exactly one
final answer arrives per `OP_WR`, so the connection never loses step.
`libbinder` retries on `EINTR` with the same structure, which now has the
write part marked consumed.

### 5.5 Other requests

| Op | Request | Answer |
|---|---|---|
| `OP_SET_MAX_THREADS` (6) | `a[0]` = count | status |
| `OP_SET_CONTEXT_MGR` (7) | | status (`-EBUSY` if there is one) |
| `OP_THREAD_EXIT` (8) | | status; the shim then closes the connection |

## 6. Known gaps

- Protocol 7 (32-bit structures). `hwbinder`, `vndbinder` and the
  Android 8 commands: see the addendum B11. Not implemented:
  `BINDER_GET_NODE_DEBUG_INFO` and `BINDER_SET_INHERIT_FIFO_PRIO`
  (`EINVAL`). Security contexts: see the addendum E11.
- `O_NONBLOCK` (card B10, 2026-12-07): honoured. The shim reads the guest
  descriptor's flags on each `BINDER_WRITE_READ` and ors `OP_FLAG_NONBLOCK`
  (bit 16) into `OP_WR`; the broker runs the write, and a read that would
  wait is answered at once with `-EAGAIN` and the write's `write_consumed`,
  as the driver does. A new thread's first read still returns `BR_NOOP`
  (the driver's "need return"). The flag belongs to the guest's open file,
  which all of a process's descriptors of one context share (they are
  duplicates), so `O_NONBLOCK` on one is on all of them; the broker's end of
  the event socket is blocking and it passes `MSG_DONTWAIT` instead.
  `tools/guest/b10.c` (`nb.py guest cprog b10` with a booted guest): 9
  checks.
- A guest signal handler that issues binder calls while its own thread is
  waiting in a binder read would interleave two requests on one connection.
- A container path so long that `<run>/binder` exceeds 107 bytes is refused
  (`open` fails with `ENAMETOOLONG`); SP8 already demands short paths.
- No latency numbers yet (card B9).

## Addendum (M3): `OP_FLUSH`

`OP_FLUSH = 9`, sent by the shim on the **process** connection when the
guest closes a binder descriptor (any duplicate except the shim's own).
Not answered. The broker calls `Binder::wake_threads`: every thread of the
process with a pending read gets its `OP_WR` answered with `-EINTR`, as the
kernel driver's `binder_flush` does. `app_process` commands (`am`, `pm`)
depend on it to let their binder threads exit.

## Addendum (B11, 2026-11-28): contexts and Android 8 commands

**Contexts.** With the `hwbinder` profile (container-layout.md section 2.1)
the guest has `/dev/binder`, `/dev/hwbinder` and `/dev/vndbinder`
(`bipc::CONTEXTS`). Each is a driver of its own: the broker runs one
`nb_binder::Binder` per context, each with its own socket in `run/`
(`binder`, `hwbinder`, `vndbinder`), its own context manager and its own
handles. Binder objects cannot pass from one context to another;
descriptors can. The shim keeps its state per context.

**The binder descriptor** is now one end of a `SOCK_DGRAM` socket pair
instead of an eventfd: readable while one byte is queued. Every socket has
an inode of its own, so the shim tells by `fstat` which context a
descriptor belongs to (all eventfds share one inode). `ioctl` skips that
look-up while a process has only one context open, as every process before
Android 8 does.

**The receive buffer is mapped shared**, whatever the guest asks for.
libbinder and libhwbinder map the driver `MAP_PRIVATE`, which the real
driver ignores. A private mapping of the memfd did not always see what the
broker wrote later through its own mapping: hwservicemanager read stale
offsets (`ipcSetDataReference: bad object offset`, `BAD_VALUE` for callers).

**Order of a failed call's answers** (Linux 4.14): a deferred
`BR_TRANSACTION_COMPLETE` goes out before the `BR_DEAD_REPLY` or
`BR_FAILED_REPLY` of the same call. Sent after it, it reached a libhwbinder
thread that was back in its loop, and libhwbinder aborts on it there.

**Commands and objects** (Linux 4.14):

| | Value | |
|---|---|---|
| `BC_TRANSACTION_SG`, `BC_REPLY_SG` | `0x40486311`, `0x40486312` | `binder_transaction_data` then `u64 buffers_size`, a multiple of 8 |
| `BINDER_TYPE_PTR` | `0x70742a85`, 40 bytes | `u32 type, u32 flags, u64 buffer, u64 length, u64 parent, u64 parent_offset` |
| `BINDER_TYPE_FDA` | `0x66646185`, 32 bytes | `u32 type, u32 pad, u64 num_fds, u64 parent, u64 parent_offset` |
| `BINDER_SET_CONTEXT_MGR_EXT` | `0x4018620d` | as `BINDER_SET_CONTEXT_MGR`; the object's flags are not kept |

The receive buffer holds the data, the offsets, then `buffers_size` bytes
for the buffers. A `PTR` object's buffer is copied there from the sender,
its `buffer` field becomes the receiver's address, and with
`PTR_HAS_PARENT` (1) that address is also written into the parent buffer
(the `PTR` object with index `parent`, an earlier one) at `parent_offset`.
An `FDA` object's `num_fds` descriptors are `u32` values in its parent
buffer at `parent_offset`; each is handed over like a `BINDER_TYPE_FD`
(the target must accept descriptors) and replaced by the receiver's
number. Objects are checked by their own size; a parent that is not an
earlier `PTR`, a fix-up or array outside the parent, or buffers larger
than `buffers_size` fail the transaction.

Linux 4.14 closes an `FDA` object's descriptors in the receiver when it
frees the buffer, and libhwbinder relies on it. The broker marks their
fix-up offsets with `FIX_CLOSE_ON_FREE` (bit 31); the shim notes them
against the transaction's buffer and closes them when the guest's
`BC_FREE_BUFFER` for that buffer has been consumed. It picks them out
before it sends the command: once the broker has freed the buffer, another
thread can receive a transaction at the same offset, and until 2026-12-25
that one's descriptors were closed too (Android 12's system_server died in
a third of its boots, with "mmap failed: 9" from its message queues). The
broker's
`scan_fds` finds the descriptors of `_SG` transactions by reading the
whole data, then each `FDA` object's array in the sender's parent buffer.

Tests: `nb-binder` `scatter_gather_buffers_and_descriptor_arrays` and
`bad_scatter_gather_fails_the_call`. On the phone, Google's Android 9
image: hwservicemanager starts ("hwservicemanager is ready now") and
serves HIDL look-ups and registrations over `/dev/hwbinder`, the HALs
register, and system_server runs (card E9). Android 7.1: `guest test m2`
13/13 and the other suites unchanged. `--trace-binder` now also prints,
for each transaction with objects, the offsets as copied and as delivered.


## Addendum (E4, 2026-12-01): protocol 7

Android 4.4 and older speak binder protocol 7, the 32-bit layout: pointers
and sizes are 32 bits. Google's 4.4 images are 32-bit only, so with the
`binder7` profile (every ROM below API 21, container-layout.md section
2.6) a guest speaks nothing else.

- **The shim** answers `BINDER_VERSION` with 7 and traps the protocol's
  `BINDER_WRITE_READ` (`0xc0186201`, a 24-byte struct of `u32` sizes,
  consumed counts and pointers). It widens the struct into the 64-bit one
  and sends it the usual way (`OP_WR`), then narrows the consumed counts
  back.
- **The broker** sets `Binder::narrow`. A command buffer is widened to
  protocol 8 before the driver reads it (`nb-binder/src/narrow.rs`):
  `BC_TRANSACTION` and `BC_REPLY` carry a 40-byte `binder_transaction_data`
  (64 in protocol 8), `BC_FREE_BUFFER` and `BC_DEAD_BINDER_DONE` a 4-byte
  pointer, `BC_INCREFS_DONE`/`BC_ACQUIRE_DONE` two of them, and
  `BC_REQUEST`/`BC_CLEAR_DEATH_NOTIFICATION` a handle and a 4-byte cookie.
  What the driver writes back (`BR_*`) is narrowed the same way. The
  consumed count is mapped back to the narrow buffer's offsets.
- **Payloads are not converted.** Sender and receiver are both 32-bit, so
  the driver reads their offsets as `u32` and their objects as 16 bytes
  (`u32 type, u32 flags, u32 binder or handle, u32 cookie`) where they
  are. The broker's descriptor scan (`scan_fds`) reads the same layout.
- Protocol 7 has no `BC_TRANSACTION_SG` and no `PTR` or `FDA` objects; a
  narrow guest has no `hwbinder` context either.

Tests: two protocol-7 cases in `nb-binder/src/tests.rs`; on the phone,
`guest test e4` (services registered by native and Java processes).

## Addendum (E11, 2026-12-06): security contexts

Android 12's keystore2 publishes its service with
`FLAT_BINDER_FLAG_TXN_SECURITY_CTX` (0x1000) and refuses every call that
arrives without the caller's SELinux context ("Cannot check permission
without calling_sid"); system_server's lock settings then abort it, in a
loop. The driver now does what Linux 5.0's does:

- A node remembers the flag from the object that created it.
- A transaction to such a node gets the context at the end of its receive
  buffer, after the scatter-gather area, 8-byte aligned, and is delivered
  as `BR_TRANSACTION_SEC_CTX` (`0x8048_7202`): the 64-byte
  `binder_transaction_data` followed by a 64-bit pointer to the string.
  Replies never carry one.
- A read delivers a transaction only with room for the larger command
  (76 bytes).

There is no real context: every sender has `u:r:nestbox:s0`, the context
the shim's fake selinuxfs reports, and that selinuxfs allows every access.
The context manager's own flags (`BINDER_SET_CONTEXT_MGR_EXT`) are still
ignored: servicemanager then asks for the caller's context by pid.

Test: `an_object_that_asks_gets_the_senders_security_context` in
`nb-binder/src/tests.rs`.

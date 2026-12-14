# SP6 — Binder driver semantics

Status: implemented for the Android 7.1 guest (2026-11-25).
Code: `runtime/nb-binder/src/lib.rs` (state machine),
`runtime/nb-binder/src/tests.rs` (scenario tests, run on the build machine).
Wire format and transport are SP5 (`binder-wire.md`).

## 1. Reference

The state machine is a port of the Linux 3.18 driver
(`drivers/staging/android/binder.c`), the one Android 7 was released with.
It is single-threaded like that driver under its global lock. Functions keep
the kernel's names where one exists, so the kernel source is the reference
for any behaviour not spelled out here:

| Here | Kernel |
|---|---|
| `thread_write` | `binder_thread_write` |
| `try_read` | `binder_thread_read`, without the sleep |
| `transaction` | `binder_transaction` |
| `inc_node`, `dec_node`, `inc_ref`, `dec_ref`, `delete_ref`, `get_ref_for_node` | `binder_inc_node`, … |
| `buffer_release` | `binder_transaction_buffer_release` |
| `pop_txn`, `send_failed_reply` | `binder_pop_transaction`, `binder_send_failed_reply` |
| `free_thread`, `node_release`, `release_work`, `release` | `binder_free_thread`, `binder_node_release`, `binder_release_work`, `binder_deferred_release` |

When porting a later Android version, diff its kernel's driver against 3.18
and apply the differences here.

One later change is already in: the deferred `BR_TRANSACTION_COMPLETE` of
Linux 4.14 (`binder_enqueue_deferred_thread_work_ilocked`, the thread's
`process_todo`), section 5. Android 7.1's libbinder handles it, as every
libbinder does on current kernels.

## 2. Interface of the crate

`Binder<F>` is pure logic. `F` is whatever stands for a descriptor in transit
(`OwnedFd` in the broker, a number in tests). It reaches the outside only
through the `Host` trait:

| Method | Purpose |
|---|---|
| `copy_in(from_pid, addr, to, off, len)` | copy from a sender's memory into a receiver's buffer |
| `buf(proc)` | a receiver's whole buffer, to read offsets and rewrite objects |
| `take_fd(n)` | a duplicate of the sender's descriptor `n` |

Entry points, one per shim request: `open`, `set_map`, `set_max_threads`,
`set_context_mgr`, `write_read`, `cancel`, `thread_exit`, `release`. None of
them blocks. Answers to `write_read` come out of `take_completions()`, either
during the same call or during a later call that produced work for the
waiting thread. `take_touched()` and `poll_ready()` drive the eventfd
(section 7).

No entry point may panic on guest input: unknown handles, wild pointers,
truncated commands and absurd sizes are covered by `bad_input_does_not_panic`.

## 3. Objects

- **Proc**: one per open; owns threads, nodes (by user pointer), refs (by
  handle and by node), a todo list, the buffer allocator, looper counters.
- **Thread**: looper state, transaction stack, todo list, two pending return
  errors, and at most one pending read.
- **Node**: an object living in a process. Counts: `internal_strong` (refs
  holding it strongly), `local_strong`, `local_weak`, and the
  `has_*` / `pending_*` flags of the `BR_INCREFS` / `BR_ACQUIRE` handshake.
  A node whose owner died stays, ownerless, while refs to it exist.
- **Ref**: a process's handle for a node. Handle 0 is reserved for the
  context manager; other handles are the smallest free number ≥ 1.
- **Txn**: a call or reply in flight. `from` (caller thread, absent for
  one-way and replies), `to_proc` / `to_thread`, the two stack links
  `from_parent` and `to_parent`, its buffer, and descriptors in transit.
- **Death**: a death notification requested through a ref.

Work items on todo lists: a transaction, "transaction complete", a node (its
owner must be told about a count change), a death.

## 4. Write, read, wait

`write_read` processes commands until the buffer ends or the thread has a
return error pending, then reads if the caller gave a read buffer.

A read delivers, in order: `BR_NOOP` (if the read buffer was empty on
entry); a pending return error; then work from the thread's todo list, and
from the process's todo list if the thread has no transaction stack and no
work of its own. At most one transaction is delivered per read; a
`BR_DEAD_BINDER` also ends the read. An item is only started if 68 bytes
remain.

If there is nothing to deliver the read becomes **pending** and the thread
counts as ready (if it waits for process work). Every operation ends with
`flush()`: for each process that had work queued, pending reads are retried,
threads in tid order, until nothing more can be delivered. This replaces the
kernel's wait queues.

The first ioctl of a new thread never blocks (the kernel's `NEED_RETURN`).

`BR_SPAWN_LOOPER` replaces the leading `BR_NOOP` of a read when no thread is
ready, none was requested, the process is below `max_threads`, and the reader
is a looper thread.

## 5. Transactions

- **Target.** Handle 0 is the context manager; another handle must be a ref
  of the caller. No ref → `BR_FAILED_REPLY`. No context manager, or the
  node's owner is dead → `BR_DEAD_REPLY`.
- **Before the first context manager** (card Z8, a difference from the
  kernel). The supervisor's broker holds a write that contains a
  synchronous call to handle 0 while no context manager has ever registered
  in that context, and runs it when the first one registers; a signal ends
  the wait with `EINTR`, nothing consumed. The kernel answers
  `BR_DEAD_REPLY`, and libbinder then sleeps a second before it asks again.
  Zygote starts in a fraction of a second here, so `system_server` could
  look for `healthd`'s `batteryproperties` before `healthd` had published
  it, and died (`BatteryService`); init restarted it 5 s later. Writes
  marked non-blocking, writes that pass descriptors, and calls after a
  context manager has gone keep the kernel's answer.
- **Nested calls.** A synchronous call from a thread that is itself handling
  a call is delivered to the thread in the target process that waits further
  up the same call chain, if there is one. Otherwise it goes to the target's
  process todo list.
- **One-way calls** to one node are serialised: the next is released when the
  receiver frees the previous one's buffer. Their data may use at most half
  of the receive buffer.
- **Objects** are translated as SP5 section 2.4. A `BINDER` object for an
  unknown pointer creates the node. Sending a `BINDER` object queues node
  work to the sending thread, which receives `BR_INCREFS` / `BR_ACQUIRE`.
- **Descriptors** need `TF_ACCEPT_FDS` on the call being replied to, or a
  target node that accepts them. They are duplicated at send time and
  installed in the receiver when the transaction is read; if it is never
  read they are closed. (The kernel installs them at send time. No guest
  code can tell the difference.)
- **Failure.** A transaction that fails half way drops the references taken
  for the objects already translated. The caller reads `BR_FAILED_REPLY` or
  `BR_DEAD_REPLY`; if it was a reply that failed, the replier reads
  `BR_TRANSACTION_COMPLETE` and the original caller reads the error.
- The sender always gets `BR_TRANSACTION_COMPLETE` once the transaction is
  queued. For a one-way call and a reply it wakes the sender like any work.
  For a synchronous call it is **deferred**: queued without making the
  thread's list readable (`process_todo` stays false), so the caller's read
  waits and returns it together with `BR_REPLY`, or with anything else that
  arrives first, such as a nested call. A synchronous call costs the caller
  one ioctl instead of two; the first ioctl of a new thread still returns at
  once (`need_return`). A return error makes deferred work visible again, so
  it is never stranded.

Scheduling priority inheritance (`binder_set_nice`) is not implemented.

## 6. Death

A process dies for binder when its process connection closes, or when the
broker's sweep (every 2 s) finds the pid gone or a zombie. The sweep exists
because a forked child that never touches binder keeps inherited copies of
its parent's sockets open.

On death (`release`):

1. If it owned the context manager node, there is no context manager.
2. Every thread is freed. A caller waiting for a thread of the dead process
   reads `BR_DEAD_REPLY`.
3. Every node is orphaned. Each ref with a death notification queues
   `BR_DEAD_BINDER` to its owner's process todo list.
4. Every ref the process held is deleted, which may tell other processes to
   release their objects (`BR_RELEASE`, `BR_DECREFS`).
5. Queued work is discarded; synchronous callers among it read
   `BR_DEAD_REPLY`.

A thread dies when its connection closes or on `BINDER_THREAD_EXIT`
(step 2 for that thread only).

`BC_REQUEST_DEATH_NOTIFICATION` on a ref whose node is already dead is
answered with `BR_DEAD_BINDER` at once. The `BC_DEAD_BINDER_DONE` /
`BC_CLEAR_DEATH_NOTIFICATION` hand-shake follows the kernel, including the
"dead and clear" state.

## 7. poll

`poll_ready(proc)` is true while the process's todo list is not empty, or a
thread that is not waiting in a read has work that wakes it
(`process_todo`) or a return error queued. After
each request the broker compares it with the eventfd's state for every
process whose queues changed and writes to or drains the eventfd on a
transition. Processes whose threads wait in blocking reads never see a
transition, because `flush()` delivers their work first.

This is per process, where the kernel's `binder_poll` answers per thread. A
process that mixes polling and blocking threads could see its descriptor
readable for work that another of its threads will take.

## 8. Tests

`cargo test -p nb-binder` (build machine): call and reply, and a second
call whose `BR_TRANSACTION_COMPLETE` waits for the reply; an object
published through the manager and called by a third process; a handle coming
home as a pointer; death notification, `BR_DEAD_REPLY` for calls in flight
and for new calls, and a leak check (no node, ref, transaction or death left
after all processes are released); descriptor passing and its failure; one-way
serialisation and `poll_ready`; cancel; hostile input.

`python tools/nb.py guest test m2 --boot` (phone, in the app sandbox): the
guest's own `servicemanager`, `service`, `dumpsys`, `healthd` (polling),
`keystore`, media services; death of `gatekeeperd` reported to the service
manager; ashmem.

Not yet covered by a test: nested calls across three processes, `BR_SPAWN_LOOPER`
under load, weak references, the 2-second sweep.

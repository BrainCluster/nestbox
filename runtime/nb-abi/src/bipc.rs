//! Messages between the shim's binder front end and the supervisor's broker.
//! Spec: docs/specs/binder-wire.md section 4.
//!
//! Transport: `SOCK_SEQPACKET` unix sockets connected to `<sock_dir>/binder`.
//! A process has one "process connection", opened by its first
//! `open("/dev/binder")`, and one connection per thread that talks to binder.
//! Every request is one [`Req`]; every answer starts with one [`Resp`].

// ioctl requests on /dev/binder (protocol version 8: 64-bit structures).
pub const PROTOCOL_VERSION: i32 = 8;
pub const BINDER_WRITE_READ: u32 = 0xc030_6201;
pub const BINDER_SET_IDLE_TIMEOUT: u32 = 0x4008_6203;
pub const BINDER_SET_MAX_THREADS: u32 = 0x4004_6205;
pub const BINDER_SET_IDLE_PRIORITY: u32 = 0x4004_6206;
pub const BINDER_SET_CONTEXT_MGR: u32 = 0x4004_6207;
pub const BINDER_THREAD_EXIT: u32 = 0x4004_6208;
pub const BINDER_VERSION: u32 = 0xc004_6209;
/// Android 8 and later (card B11): `BINDER_SET_CONTEXT_MGR` with a
/// `flat_binder_object` whose flags the driver keeps for the node. Handled
/// as `BINDER_SET_CONTEXT_MGR`.
pub const BINDER_SET_CONTEXT_MGR_EXT: u32 = 0x4018_620d;
/// Protocol 7 (Android 4.4 and older, card E4): `struct binder_write_read`
/// of six 32-bit fields. The other requests are the same in both.
pub const PROTOCOL_VERSION_7: i32 = 7;
pub const BINDER_WRITE_READ_32: u32 = 0xc018_6201;
/// Every request number above: the shim traps exactly these.
pub const BINDER_IOCTLS: &[u32] = &[
    BINDER_WRITE_READ,
    BINDER_WRITE_READ_32,
    BINDER_SET_IDLE_TIMEOUT,
    BINDER_SET_MAX_THREADS,
    BINDER_SET_IDLE_PRIORITY,
    BINDER_SET_CONTEXT_MGR,
    BINDER_THREAD_EXIT,
    BINDER_VERSION,
    BINDER_SET_CONTEXT_MGR_EXT,
];

/// File name of the broker's listening socket inside the container's `run/`.
pub const SOCK_NAME: &[u8] = b"binder";

/// The binder contexts (card B11): device path and the broker's socket in
/// `run/`. Each is a driver of its own, with its own context manager and
/// handles; binder objects cannot pass from one to another. Only
/// `/dev/binder` exists without the `hwbinder` profile.
pub const CONTEXTS: [(&[u8], &[u8]); 3] = [
    (b"/dev/binder", SOCK_NAME),
    (b"/dev/hwbinder", b"hwbinder"),
    (b"/dev/vndbinder", b"vndbinder"),
];

/// Set in a fix-up offset of an `OP_WR` answer: a descriptor of a
/// `BINDER_TYPE_FDA` object. The driver closes those in the receiver when it
/// frees the buffer (Linux 4.14), so the shim does it on `BC_FREE_BUFFER`.
pub const FIX_CLOSE_ON_FREE: u32 = 1 << 31;

/// First message on a process connection. Answer: status, and the receive
/// buffer's memfd as `SCM_RIGHTS`.
pub const OP_OPEN: u32 = 1;
/// The guest mapped the buffer. `a = [address, size]`.
pub const OP_MAP: u32 = 2;
/// `BINDER_WRITE_READ`.
/// `a = [write_buffer, write_size, write_consumed, read_size, read_consumed]`.
pub const OP_WR: u32 = 3;
/// Or'ed into `OP_WR`: the guest's descriptor has `O_NONBLOCK` (card B10).
/// A read that would wait is answered at once with `-EAGAIN`, after the
/// write part, as the driver does.
pub const OP_FLAG_NONBLOCK: u32 = 1 << 16;
/// A signal interrupted the wait for the answer to `OP_WR`. Not answered
/// itself: the pending `OP_WR` is answered with `-EINTR` unless its real
/// answer is already on the way.
pub const OP_CANCEL: u32 = 4;
/// Answer to `ST_NEED_FDS`: the requested descriptors as `SCM_RIGHTS`, in
/// order. `a[0] != 0` means they could not be sent.
pub const OP_FDS: u32 = 5;
/// `BINDER_SET_MAX_THREADS`. `a = [count]`.
pub const OP_SET_MAX_THREADS: u32 = 6;
/// `BINDER_SET_CONTEXT_MGR`.
pub const OP_SET_CONTEXT_MGR: u32 = 7;
/// `BINDER_THREAD_EXIT`. The shim closes the connection after the answer.
pub const OP_THREAD_EXIT: u32 = 8;
/// The process closed a binder descriptor (the driver's `flush`). Sent on
/// the process connection, not answered: every `OP_WR` of the process that
/// is waiting for work is answered with `-EINTR`.
pub const OP_FLUSH: u32 = 9;

/// `Resp::status`: the broker needs descriptors of the sender before it can
/// continue. `nfix` descriptor numbers follow the header.
pub const ST_NEED_FDS: i32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Req {
    pub op: u32,
    pub pid: i32,
    pub tid: i32,
    /// The caller's guest effective uid, reported to transaction receivers.
    pub euid: u32,
    pub a: [u64; 5],
}

/// Followed by `nfix` `u32` values, then `read_len` bytes for the guest's
/// read buffer. For a final `OP_WR` answer the `u32` values are offsets in
/// the receive buffer; descriptor `i` of the message's `SCM_RIGHTS` must be
/// stored (as a `u32`) at offset `i`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Resp {
    /// 0, a negative errno, or `ST_NEED_FDS`.
    pub status: i32,
    pub nfix: u32,
    pub write_consumed: u64,
    pub read_len: u32,
    pub _pad: u32,
}

pub const MAX_FDS: usize = 250;
pub const MAX_READ: usize = 4096;
/// Largest answer: header, fix-ups, read data.
pub const MAX_RESP: usize = core::mem::size_of::<Resp>() + 4 * MAX_FDS + MAX_READ;

const _: () = assert!(core::mem::size_of::<Req>() == 56);
const _: () = assert!(core::mem::size_of::<Resp>() == 24);

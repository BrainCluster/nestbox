//! Binder wire constants for protocol version 8 (64-bit structures), the only
//! variant an arm64 Android image uses, for 32-bit processes too.
//! Spec: docs/specs/binder-wire.md.

// The ioctl request numbers live in `nb_abi::bipc`, next to the shim that
// traps them.
pub use nb_abi::bipc::{
    BINDER_SET_CONTEXT_MGR, BINDER_SET_MAX_THREADS, BINDER_THREAD_EXIT, BINDER_VERSION,
    BINDER_WRITE_READ, FIX_CLOSE_ON_FREE, PROTOCOL_VERSION,
};

// Commands a process writes. Bits 16..30 of each value are the size of the
// argument that follows it.
pub const BC_TRANSACTION: u32 = 0x4040_6300;
pub const BC_REPLY: u32 = 0x4040_6301;
pub const BC_ACQUIRE_RESULT: u32 = 0x4004_6302;
pub const BC_FREE_BUFFER: u32 = 0x4008_6303;
pub const BC_INCREFS: u32 = 0x4004_6304;
pub const BC_ACQUIRE: u32 = 0x4004_6305;
pub const BC_RELEASE: u32 = 0x4004_6306;
pub const BC_DECREFS: u32 = 0x4004_6307;
pub const BC_INCREFS_DONE: u32 = 0x4010_6308;
pub const BC_ACQUIRE_DONE: u32 = 0x4010_6309;
pub const BC_ATTEMPT_ACQUIRE: u32 = 0x4008_630a;
pub const BC_REGISTER_LOOPER: u32 = 0x0000_630b;
pub const BC_ENTER_LOOPER: u32 = 0x0000_630c;
pub const BC_EXIT_LOOPER: u32 = 0x0000_630d;
pub const BC_REQUEST_DEATH_NOTIFICATION: u32 = 0x400c_630e;
pub const BC_CLEAR_DEATH_NOTIFICATION: u32 = 0x400c_630f;
pub const BC_DEAD_BINDER_DONE: u32 = 0x4008_6310;
/// Android 8 and later (Linux 4.14): `binder_transaction_data_sg`, the
/// transaction followed by `u64 buffers_size`, the room the `PTR` objects'
/// buffers take.
pub const BC_TRANSACTION_SG: u32 = 0x4048_6311;
pub const BC_REPLY_SG: u32 = 0x4048_6312;

// Commands a process reads.
pub const BR_ERROR: u32 = 0x8004_7200;
pub const BR_OK: u32 = 0x0000_7201;
pub const BR_TRANSACTION: u32 = 0x8040_7202;
pub const BR_REPLY: u32 = 0x8040_7203;
/// `BR_TRANSACTION` with the sender's security context after the
/// transaction data (`struct binder_transaction_data_secctx`, Linux 5.0).
pub const BR_TRANSACTION_SEC_CTX: u32 = 0x8048_7202;
pub const BR_DEAD_REPLY: u32 = 0x0000_7205;
pub const BR_TRANSACTION_COMPLETE: u32 = 0x0000_7206;
pub const BR_INCREFS: u32 = 0x8010_7207;
pub const BR_ACQUIRE: u32 = 0x8010_7208;
pub const BR_RELEASE: u32 = 0x8010_7209;
pub const BR_DECREFS: u32 = 0x8010_720a;
pub const BR_NOOP: u32 = 0x0000_720c;
pub const BR_SPAWN_LOOPER: u32 = 0x0000_720d;
pub const BR_DEAD_BINDER: u32 = 0x8008_720f;
pub const BR_CLEAR_DEATH_NOTIFICATION_DONE: u32 = 0x8008_7210;
pub const BR_FAILED_REPLY: u32 = 0x0000_7211;

// struct binder_transaction_data: field offsets and size.
pub const TR_TARGET: usize = 0;
pub const TR_COOKIE: usize = 8;
pub const TR_CODE: usize = 16;
pub const TR_FLAGS: usize = 20;
pub const TR_SENDER_PID: usize = 24;
pub const TR_SENDER_EUID: usize = 28;
pub const TR_DATA_SIZE: usize = 32;
pub const TR_OFFSETS_SIZE: usize = 40;
pub const TR_DATA_PTR: usize = 48;
pub const TR_OFFSETS_PTR: usize = 56;
pub const TR_SIZE: usize = 64;

pub const TF_ONE_WAY: u32 = 0x01;
pub const TF_ACCEPT_FDS: u32 = 0x10;

// struct flat_binder_object: { u32 type; u32 flags; u64 binder|handle; u64 cookie }.
pub const OBJ_SIZE: usize = 24;
pub const TYPE_BINDER: u32 = 0x7362_2a85;
pub const TYPE_WEAK_BINDER: u32 = 0x7762_2a85;
pub const TYPE_HANDLE: u32 = 0x7368_2a85;
pub const TYPE_WEAK_HANDLE: u32 = 0x7768_2a85;
pub const TYPE_FD: u32 = 0x6664_2a85;
pub const FLAG_ACCEPTS_FDS: u32 = 0x100;
/// The node wants the sender's security context with each transaction.
pub const FLAG_TXN_SECURITY_CTX: u32 = 0x1000;

// Android 8 and later (Linux 4.14). `struct binder_buffer_object`:
// { u32 type; u32 flags; u64 buffer; u64 length; u64 parent; u64 parent_offset }.
pub const TYPE_PTR: u32 = 0x7074_2a85;
pub const PTR_SIZE: usize = 40;
/// The `parent` and `parent_offset` fields are valid: the buffer's address
/// is also written into the parent buffer at that offset.
pub const PTR_HAS_PARENT: u32 = 0x01;
// `struct binder_fd_array_object`:
// { u32 type; u32 pad; u64 num_fds; u64 parent; u64 parent_offset }.
// The descriptors are u32 values inside the parent buffer.
pub const TYPE_FDA: u32 = 0x6664_6185;
pub const FDA_SIZE: usize = 32;

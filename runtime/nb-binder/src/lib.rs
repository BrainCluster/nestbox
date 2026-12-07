//! The binder driver's state machine, reimplemented in userspace.
//! Specs: docs/specs/binder-wire.md (SP5), binder-semantics.md (SP6).
//!
//! This crate is pure logic: it never touches a file descriptor or another
//! process's memory itself. The supervisor's broker feeds it the commands a
//! guest thread wrote, and a [`Host`] gives it access to guest memory and to
//! the receive buffers. That keeps it testable on the build machine.
//!
//! The structure follows the Linux 3.18 driver (the one Android 7 shipped
//! with) function by function, so the kernel source stays usable as the
//! reference for behaviour.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

pub mod narrow;
pub mod wire;
use wire::*;

pub type ProcId = u32;
type Id = u64;

/// Access to the world outside the state machine.
pub trait Host {
    /// A file descriptor in transit between two guest processes.
    type Fd;
    /// Copies `len` bytes at `addr` in process `from_pid` to offset `off` of
    /// the receive buffer of `to`. False if the source is not readable.
    fn copy_in(&mut self, from_pid: i32, addr: u64, to: ProcId, off: usize, len: usize) -> bool;
    /// The whole receive buffer of `p`.
    fn buf(&mut self, p: ProcId) -> &mut [u8];
    /// The sending thread's descriptor `fd`, duplicated for transfer.
    fn take_fd(&mut self, fd: u32) -> Option<Self::Fd>;
}

/// The answer to one `BINDER_WRITE_READ`, for the thread `(proc, tid)`.
pub struct Completion<F> {
    pub proc: ProcId,
    pub tid: i32,
    /// 0 or a negative errno: the ioctl's return value.
    pub status: i32,
    pub write_consumed: u64,
    /// Bytes to append to the caller's read buffer.
    pub data: Vec<u8>,
    /// Descriptors to install in the receiver. The `u32` is the offset in the
    /// receiver's buffer where the new descriptor number must be stored.
    pub fds: Vec<(u32, F)>,
}

/// Most descriptors one transaction may carry (one `SCM_RIGHTS` message).
pub const MAX_FDS: usize = 250;
/// Most bytes one read returns.
pub const MAX_READ: usize = 4096;
/// Largest receive buffer (the kernel's limit).
pub const MAX_MAP: usize = 4 << 20;

/// The security context every sender has (with its NUL), as the shim's fake
/// selinuxfs reports a process's context.
const SECCTX: &[u8] = b"u:r:nestbox:s0\0";

const EINVAL: i32 = 22;
const EFAULT: i32 = 14;
const EINTR: i32 = 4;
const EBUSY: i32 = 16;

const LOOPER_REGISTERED: u32 = 1;
const LOOPER_ENTERED: u32 = 2;
const LOOPER_EXITED: u32 = 4;
const LOOPER_INVALID: u32 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ListId {
    Thread(ProcId, i32),
    Proc(ProcId),
    Async(Id),
    Delivered(ProcId),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Work {
    Txn(Id),
    TxnComplete,
    Node(Id),
    Death(Id),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DeathKind {
    Dead,
    DeadAndClear,
    Clear,
}

struct Death {
    cookie: u64,
    kind: DeathKind,
    queued: Option<ListId>,
}

struct Node {
    proc: Option<ProcId>,
    ptr: u64,
    cookie: u64,
    internal_strong: i32,
    local_weak: i32,
    local_strong: i32,
    has_strong: bool,
    pending_strong: bool,
    has_weak: bool,
    pending_weak: bool,
    has_async: bool,
    accept_fds: bool,
    /// `FLAT_BINDER_FLAG_TXN_SECURITY_CTX`: transactions to it carry the
    /// sender's security context (Android 12's keystore2 refuses calls
    /// without one, card E11).
    txn_security_ctx: bool,
    async_todo: VecDeque<Work>,
    refs: Vec<Id>,
    queued: Option<ListId>,
}

struct Ref {
    proc: ProcId,
    node: Id,
    desc: u32,
    strong: i32,
    weak: i32,
    death: Option<Id>,
}

struct Txn<F> {
    from: Option<(ProcId, i32)>,
    from_parent: Option<Id>,
    to_proc: Option<ProcId>,
    to_thread: Option<i32>,
    to_parent: Option<Id>,
    buffer: Option<(ProcId, usize)>,
    code: u32,
    flags: u32,
    sender_euid: u32,
    sender_pid: i32,
    fds: Vec<(u32, F)>,
}

struct Buf {
    size: usize,
    data_size: usize,
    offsets_size: usize,
    allow_user_free: bool,
    is_async: bool,
    txn: Option<Id>,
    target_node: Option<Id>,
    /// Offset in the buffer of the sender's security context, if it has one.
    secctx: Option<usize>,
}

#[derive(Clone, Copy)]
struct Pending {
    avail: usize,
    first: bool,
    proc_work: bool,
    write_consumed: u64,
}

struct Thread {
    looper: u32,
    need_return: bool,
    stack: Option<Id>,
    todo: VecDeque<Work>,
    /// `todo` holds work that wakes the thread (the driver's
    /// `process_todo`): false while it holds only deferred work, the
    /// `BR_TRANSACTION_COMPLETE` of a synchronous call, which is delivered
    /// with the reply instead of in a read of its own.
    process_todo: bool,
    return_error: u32,
    return_error2: u32,
    pending: Option<Pending>,
}

struct Proc {
    pid: i32,
    threads: BTreeMap<i32, Thread>,
    nodes: HashMap<u64, Id>,
    refs_by_desc: BTreeMap<u32, Id>,
    refs_by_node: HashMap<Id, Id>,
    todo: VecDeque<Work>,
    map_base: u64,
    map_size: usize,
    bufs: BTreeMap<usize, Buf>,
    free_async: usize,
    max_threads: u32,
    requested_threads: u32,
    requested_started: u32,
    ready_threads: u32,
}

enum Read<F> {
    Data(Vec<u8>, Vec<(u32, F)>),
    /// Nothing to deliver. The flag says whether the thread waits for
    /// process-wide work.
    Block(bool),
}

pub struct Binder<F> {
    procs: HashMap<ProcId, Proc>,
    nodes: HashMap<Id, Node>,
    refs: HashMap<Id, Ref>,
    txns: HashMap<Id, Txn<F>>,
    deaths: HashMap<Id, Death>,
    next_id: Id,
    next_proc: ProcId,
    ctx_mgr: Option<Id>,
    dirty: BTreeSet<ProcId>,
    /// Processes whose queues changed since `take_touched`.
    touched: BTreeSet<ProcId>,
    out: Vec<Completion<F>>,
    /// Print one line per transaction to stderr.
    pub trace: bool,
    /// Protocol 7, 32-bit structures (card E4, [`narrow`]).
    pub narrow: bool,
}

fn align8(n: usize) -> usize {
    (n + 7) & !7
}

fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64le(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

impl<F> Default for Binder<F> {
    fn default() -> Self {
        Self::new()
    }
}

impl<F> Binder<F> {
    pub fn new() -> Self {
        Binder {
            procs: HashMap::new(),
            nodes: HashMap::new(),
            refs: HashMap::new(),
            txns: HashMap::new(),
            deaths: HashMap::new(),
            next_id: 1,
            next_proc: 1,
            ctx_mgr: None,
            dirty: BTreeSet::new(),
            touched: BTreeSet::new(),
            out: Vec::new(),
            trace: false,
            narrow: false,
        }
    }

    /// Size of an entry of a transaction's offsets array.
    fn off_entry(&self) -> usize {
        if self.narrow { 4 } else { 8 }
    }

    /// Entry `i` of the offsets array at `at`.
    fn off_at(&self, mem: &[u8], at: usize, i: usize) -> usize {
        if self.narrow {
            u32le(mem, at + i * 4) as usize
        } else {
            u64le(mem, at + i * 8) as usize
        }
    }

    /// The size of a `flat_binder_object`.
    fn obj_size(&self) -> usize {
        if self.narrow {
            narrow::OBJ_SIZE
        } else {
            OBJ_SIZE
        }
    }

    /// A `flat_binder_object`'s `binder` or `handle`, and `cookie`.
    fn obj_vals(&self, mem: &[u8], at: usize) -> (u64, u64) {
        if self.narrow {
            (u32le(mem, at + 8) as u64, u32le(mem, at + 12) as u64)
        } else {
            (u64le(mem, at + 8), u64le(mem, at + 16))
        }
    }

    /// Notes that work was queued for `p`: a waiting thread may be able to
    /// continue, and what `poll` reports for the process may have changed.
    fn mark(&mut self, p: ProcId) {
        self.dirty.insert(p);
        self.touched.insert(p);
    }

    fn id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id
    }

    // -----------------------------------------------------------------------
    // Entry points (one per message from a guest)
    // -----------------------------------------------------------------------

    /// A process opened `/dev/binder`.
    pub fn open(&mut self, pid: i32) -> ProcId {
        let p = self.next_proc;
        self.next_proc += 1;
        self.procs.insert(
            p,
            Proc {
                pid,
                threads: BTreeMap::new(),
                nodes: HashMap::new(),
                refs_by_desc: BTreeMap::new(),
                refs_by_node: HashMap::new(),
                todo: VecDeque::new(),
                map_base: 0,
                map_size: 0,
                bufs: BTreeMap::new(),
                free_async: 0,
                max_threads: 0,
                requested_threads: 0,
                requested_started: 0,
                ready_threads: 0,
            },
        );
        p
    }

    /// Where process `p` mapped its receive buffer.
    pub fn map_base(&self, p: ProcId) -> u64 {
        self.procs.get(&p).map_or(0, |x| x.map_base)
    }

    pub fn pid_of(&self, p: ProcId) -> Option<i32> {
        self.procs.get(&p).map(|x| x.pid)
    }

    /// The process mapped its receive buffer at `base`.
    pub fn set_map(&mut self, p: ProcId, base: u64, size: usize) -> i32 {
        let Some(pr) = self.procs.get_mut(&p) else {
            return -EINVAL;
        };
        if pr.map_size != 0 {
            return -EBUSY;
        }
        pr.map_base = base;
        pr.map_size = size.min(MAX_MAP);
        pr.free_async = pr.map_size / 2;
        0
    }

    pub fn set_max_threads(&mut self, p: ProcId, tid: i32, n: u32) -> i32 {
        if !self.thread(p, tid) {
            return -EINVAL;
        }
        self.procs.get_mut(&p).unwrap().max_threads = n;
        self.ioctl_done(p, tid);
        0
    }

    pub fn set_context_mgr(&mut self, p: ProcId, tid: i32) -> i32 {
        if !self.thread(p, tid) {
            return -EINVAL;
        }
        self.ioctl_done(p, tid);
        if self.ctx_mgr.is_some() {
            return -EBUSY;
        }
        let n = self.new_node(p, 0, 0);
        let node = self.nodes.get_mut(&n).unwrap();
        node.local_weak += 1;
        node.local_strong += 1;
        node.has_strong = true;
        node.has_weak = true;
        self.ctx_mgr = Some(n);
        0
    }

    /// `BINDER_THREAD_EXIT`, or the thread's connection closed.
    pub fn thread_exit(&mut self, p: ProcId, tid: i32) {
        self.touched.insert(p);
        self.free_thread(p, tid);
        self.flush();
    }

    /// The process is gone: everything it owned dies with it.
    pub fn release(&mut self, p: ProcId) {
        if !self.procs.contains_key(&p) {
            return;
        }
        if let Some(c) = self.ctx_mgr
            && self.nodes.get(&c).is_none_or(|n| n.proc == Some(p))
        {
            self.ctx_mgr = None;
        }
        let tids: Vec<i32> = self.procs[&p].threads.keys().copied().collect();
        for tid in tids {
            self.free_thread(p, tid);
        }
        let nodes: Vec<Id> = self.procs[&p].nodes.values().copied().collect();
        self.procs.get_mut(&p).unwrap().nodes.clear();
        for n in nodes {
            self.node_release(n);
        }
        let refs: Vec<Id> = self.procs[&p].refs_by_desc.values().copied().collect();
        for r in refs {
            self.delete_ref(r);
        }
        let todo = std::mem::take(&mut self.procs.get_mut(&p).unwrap().todo);
        self.release_work(todo);
        let pr = self.procs.remove(&p).unwrap();
        for b in pr.bufs.values() {
            if let Some(t) = b.txn
                && let Some(t) = self.txns.get_mut(&t)
            {
                t.buffer = None;
            }
        }
        self.dirty.remove(&p);
        self.flush();
    }

    /// One `BINDER_WRITE_READ`. `wdata` is the unconsumed part of the write
    /// buffer. The answer arrives through [`Binder::take_completions`], at
    /// once or after a later call if the read has to wait.
    pub fn write_read<H: Host<Fd = F>>(
        &mut self,
        host: &mut H,
        p: ProcId,
        tid: i32,
        euid: u32,
        wdata: &[u8],
        wconsumed: u64,
        rsize: usize,
        rconsumed: usize,
    ) {
        let done = |status, write_consumed| Completion {
            proc: p,
            tid,
            status,
            write_consumed,
            data: Vec::new(),
            fds: Vec::new(),
        };
        if !self.thread(p, tid) {
            self.out.push(done(-EINVAL, wconsumed));
            return;
        }
        self.touched.insert(p);
        if self.th(p, tid).pending.is_some() {
            // A second request while one is waiting: the shim never does this.
            self.out.push(done(-EINVAL, wconsumed));
            return;
        }
        let (used, status) = if self.narrow {
            let (wide, marks) = narrow::widen(wdata);
            let (used, status) = self.thread_write(host, p, tid, euid, &wide);
            (narrow::consumed(&marks, used), status)
        } else {
            self.thread_write(host, p, tid, euid, wdata)
        };
        let wc = wconsumed + used as u64;
        let avail = rsize.saturating_sub(rconsumed).min(MAX_READ);
        if status != 0 || avail == 0 {
            self.out.push(done(status, wc));
        } else {
            match self.try_read(p, tid, avail, rconsumed == 0) {
                Read::Data(data, fds) => self.out.push(Completion {
                    data,
                    fds,
                    ..done(0, wc)
                }),
                Read::Block(proc_work) => {
                    self.th(p, tid).pending = Some(Pending {
                        avail,
                        first: rconsumed == 0,
                        proc_work,
                        write_consumed: wc,
                    });
                    if proc_work {
                        self.procs.get_mut(&p).unwrap().ready_threads += 1;
                    }
                }
            }
        }
        self.ioctl_done(p, tid);
        self.flush();
    }

    /// The thread was interrupted by a signal while waiting in a read.
    /// Produces an `EINTR` completion unless the read already completed.
    pub fn cancel(&mut self, p: ProcId, tid: i32) {
        self.cancel_with(p, tid, -EINTR);
    }

    /// Ends the read the thread waits in with `status`, if it waits:
    /// `-EINTR` for a signal, `-EAGAIN` for a non-blocking descriptor
    /// (card B10).
    pub fn cancel_with(&mut self, p: ProcId, tid: i32, status: i32) {
        let Some(th) = self.procs.get_mut(&p).and_then(|x| x.threads.get_mut(&tid)) else {
            return;
        };
        if let Some(pend) = th.pending.take() {
            if pend.proc_work {
                self.procs.get_mut(&p).unwrap().ready_threads -= 1;
            }
            self.out.push(Completion {
                proc: p,
                tid,
                status,
                write_consumed: pend.write_consumed,
                data: Vec::new(),
                fds: Vec::new(),
            });
        }
    }

    /// The process closed a binder descriptor (`binder_flush`): every thread
    /// of it that waits in a read returns to user space.
    pub fn wake_threads(&mut self, p: ProcId) {
        let tids: Vec<i32> = self
            .procs
            .get(&p)
            .map(|x| x.threads.keys().copied().collect())
            .unwrap_or_default();
        for tid in tids {
            self.cancel(p, tid);
        }
    }

    pub fn take_completions(&mut self) -> Vec<Completion<F>> {
        let mut out = std::mem::take(&mut self.out);
        if self.narrow {
            for c in &mut out {
                c.data = narrow::narrow(&c.data);
            }
        }
        out
    }

    /// Processes for which [`Binder::poll_ready`] may have changed.
    pub fn take_touched(&mut self) -> Vec<ProcId> {
        std::mem::take(&mut self.touched).into_iter().collect()
    }

    /// What `poll` on the process's binder descriptor reports: true while
    /// work is queued that no thread is waiting in a read to take.
    pub fn poll_ready(&self, p: ProcId) -> bool {
        self.procs.get(&p).is_some_and(|pr| {
            !pr.todo.is_empty()
                || pr
                    .threads
                    .values()
                    .any(|t| t.pending.is_none() && (t.process_todo || t.return_error != BR_OK))
        })
    }

    /// Number of live objects, for leak checks: (nodes, refs, transactions).
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.nodes.len(), self.refs.len(), self.txns.len())
    }

    // -----------------------------------------------------------------------
    // Small accessors
    // -----------------------------------------------------------------------

    /// Makes sure the thread exists. False if the process does not.
    fn thread(&mut self, p: ProcId, tid: i32) -> bool {
        let Some(pr) = self.procs.get_mut(&p) else {
            return false;
        };
        pr.threads.entry(tid).or_insert_with(|| Thread {
            looper: 0,
            need_return: true,
            stack: None,
            todo: VecDeque::new(),
            process_todo: false,
            return_error: BR_OK,
            return_error2: BR_OK,
            pending: None,
        });
        true
    }

    fn th(&mut self, p: ProcId, tid: i32) -> &mut Thread {
        self.procs
            .get_mut(&p)
            .and_then(|x| x.threads.get_mut(&tid))
            .expect("thread exists")
    }

    fn th_opt(&mut self, t: (ProcId, i32)) -> Option<&mut Thread> {
        self.procs
            .get_mut(&t.0)
            .and_then(|x| x.threads.get_mut(&t.1))
    }

    fn ioctl_done(&mut self, p: ProcId, tid: i32) {
        if let Some(t) = self.th_opt((p, tid)) {
            t.need_return = false;
        }
    }

    fn list(&mut self, l: ListId) -> Option<&mut VecDeque<Work>> {
        match l {
            ListId::Thread(p, t) => self.th_opt((p, t)).map(|x| &mut x.todo),
            ListId::Proc(p) => self.procs.get_mut(&p).map(|x| &mut x.todo),
            ListId::Async(n) => self.nodes.get_mut(&n).map(|x| &mut x.async_todo),
            ListId::Delivered(_) => None,
        }
    }

    /// Appends work and notes that someone may have to wake up.
    fn push(&mut self, l: ListId, w: Work) {
        if let Some(q) = self.list(l) {
            q.push_back(w);
        }
        if let ListId::Thread(p, t) = l
            && let Some(th) = self.th_opt((p, t))
        {
            th.process_todo = true;
        }
        match l {
            ListId::Thread(p, _) | ListId::Proc(p) => {
                self.mark(p);
            }
            _ => {}
        }
    }

    /// Appends work to a thread's list without waking it
    /// (binder_enqueue_deferred_thread_work_ilocked).
    fn push_deferred(&mut self, p: ProcId, tid: i32, w: Work) {
        if let Some(th) = self.th_opt((p, tid)) {
            th.todo.push_back(w);
        }
    }

    fn unqueue(&mut self, l: ListId, w: Work) {
        if let Some(q) = self.list(l) {
            q.retain(|x| *x != w);
        }
        if let ListId::Thread(p, t) = l
            && let Some(th) = self.th_opt((p, t))
            && th.todo.is_empty()
        {
            th.process_todo = false;
        }
    }

    // -----------------------------------------------------------------------
    // Nodes and references (binder_inc_node, binder_dec_ref, ...)
    // -----------------------------------------------------------------------

    fn new_node(&mut self, p: ProcId, ptr: u64, cookie: u64) -> Id {
        let id = self.id();
        self.nodes.insert(
            id,
            Node {
                proc: Some(p),
                ptr,
                cookie,
                internal_strong: 0,
                local_weak: 0,
                local_strong: 0,
                has_strong: false,
                pending_strong: false,
                has_weak: false,
                pending_weak: false,
                has_async: false,
                accept_fds: false,
                txn_security_ctx: false,
                async_todo: VecDeque::new(),
                refs: Vec::new(),
                queued: None,
            },
        );
        self.procs.get_mut(&p).unwrap().nodes.insert(ptr, id);
        id
    }

    fn inc_node(&mut self, id: Id, strong: bool, internal: bool, target: Option<ListId>) -> bool {
        let is_ctx = self.ctx_mgr == Some(id);
        let Some(n) = self.nodes.get_mut(&id) else {
            return false;
        };
        if strong {
            if internal {
                if target.is_none() && n.internal_strong == 0 && !(is_ctx && n.has_strong) {
                    return false;
                }
                n.internal_strong += 1;
            } else {
                n.local_strong += 1;
            }
            if !n.has_strong
                && let Some(t) = target
            {
                let old = n.queued.replace(t);
                if let Some(old) = old {
                    self.unqueue(old, Work::Node(id));
                }
                self.push(t, Work::Node(id));
            }
        } else {
            if !internal {
                n.local_weak += 1;
            }
            if !n.has_weak && n.queued.is_none() {
                let Some(t) = target else {
                    return false;
                };
                n.queued = Some(t);
                self.push(t, Work::Node(id));
            }
        }
        true
    }

    fn dec_node(&mut self, id: Id, strong: bool, internal: bool) {
        let Some(n) = self.nodes.get_mut(&id) else {
            return;
        };
        if strong {
            if internal {
                n.internal_strong -= 1;
            } else {
                n.local_strong -= 1;
            }
            if n.local_strong > 0 || n.internal_strong > 0 {
                return;
            }
        } else {
            if !internal {
                n.local_weak -= 1;
            }
            if n.local_weak > 0 || !n.refs.is_empty() {
                return;
            }
        }
        if let Some(p) = n.proc
            && (n.has_strong || n.has_weak)
        {
            if n.queued.is_none() {
                n.queued = Some(ListId::Proc(p));
                self.push(ListId::Proc(p), Work::Node(id));
            }
        } else if n.refs.is_empty() && n.local_strong <= 0 && n.local_weak <= 0 {
            let (queued, proc, ptr) = (n.queued.take(), n.proc, n.ptr);
            if let Some(q) = queued {
                self.unqueue(q, Work::Node(id));
            }
            if let Some(p) = proc
                && let Some(pr) = self.procs.get_mut(&p)
                && pr.nodes.get(&ptr) == Some(&id)
            {
                pr.nodes.remove(&ptr);
            }
            self.nodes.remove(&id);
        }
    }

    fn get_ref(&self, p: ProcId, desc: u32) -> Option<Id> {
        self.procs.get(&p)?.refs_by_desc.get(&desc).copied()
    }

    fn get_ref_for_node(&mut self, p: ProcId, node: Id) -> Id {
        let is_ctx = self.ctx_mgr == Some(node);
        let pr = self.procs.get_mut(&p).expect("proc exists");
        if let Some(&r) = pr.refs_by_node.get(&node) {
            return r;
        }
        let mut desc = if is_ctx { 0 } else { 1 };
        for &d in pr.refs_by_desc.keys() {
            if d > desc {
                break;
            }
            desc = d + 1;
        }
        self.next_id += 1;
        let id = self.next_id;
        pr.refs_by_desc.insert(desc, id);
        pr.refs_by_node.insert(node, id);
        self.refs.insert(
            id,
            Ref {
                proc: p,
                node,
                desc,
                strong: 0,
                weak: 0,
                death: None,
            },
        );
        self.nodes.get_mut(&node).unwrap().refs.push(id);
        id
    }

    fn inc_ref(&mut self, id: Id, strong: bool, target: Option<ListId>) -> bool {
        let Some(r) = self.refs.get(&id) else {
            return false;
        };
        let (node, count) = (r.node, if strong { r.strong } else { r.weak });
        if count == 0 && !self.inc_node(node, strong, true, target) {
            return false;
        }
        let r = self.refs.get_mut(&id).unwrap();
        if strong {
            r.strong += 1;
        } else {
            r.weak += 1;
        }
        true
    }

    fn dec_ref(&mut self, id: Id, strong: bool) -> bool {
        let Some(r) = self.refs.get_mut(&id) else {
            return false;
        };
        if strong {
            if r.strong == 0 {
                return false;
            }
            r.strong -= 1;
            if r.strong == 0 {
                let node = r.node;
                self.dec_node(node, true, true);
            }
        } else {
            if r.weak == 0 {
                return false;
            }
            r.weak -= 1;
        }
        if let Some(r) = self.refs.get(&id)
            && r.strong == 0
            && r.weak == 0
        {
            self.delete_ref(id);
        }
        true
    }

    fn delete_ref(&mut self, id: Id) {
        let Some(r) = self.refs.remove(&id) else {
            return;
        };
        if let Some(pr) = self.procs.get_mut(&r.proc) {
            pr.refs_by_desc.remove(&r.desc);
            pr.refs_by_node.remove(&r.node);
        }
        if r.strong > 0 {
            self.dec_node(r.node, true, true);
        }
        if let Some(n) = self.nodes.get_mut(&r.node) {
            n.refs.retain(|x| *x != id);
        }
        self.dec_node(r.node, false, true);
        if let Some(d) = r.death
            && let Some(death) = self.deaths.remove(&d)
            && let Some(q) = death.queued
        {
            self.unqueue(q, Work::Death(d));
        }
    }

    // -----------------------------------------------------------------------
    // Receive buffers
    // -----------------------------------------------------------------------

    fn alloc_buf(
        &mut self,
        p: ProcId,
        data: usize,
        offsets: usize,
        extra: usize,
        is_async: bool,
    ) -> Option<usize> {
        let pr = self.procs.get_mut(&p)?;
        if data > pr.map_size || offsets > pr.map_size || extra > pr.map_size {
            return None;
        }
        let size = (align8(data) + align8(offsets) + align8(extra)).max(8);
        if size > pr.map_size || (is_async && pr.free_async < size) {
            return None;
        }
        let mut at = 0;
        for (&o, b) in &pr.bufs {
            if o - at >= size {
                break;
            }
            at = o + b.size;
        }
        if at + size > pr.map_size {
            return None;
        }
        if is_async {
            pr.free_async -= size;
        }
        pr.bufs.insert(
            at,
            Buf {
                size,
                data_size: data,
                offsets_size: offsets,
                allow_user_free: false,
                is_async,
                txn: None,
                target_node: None,
                secctx: None,
            },
        );
        Some(at)
    }

    fn free_buf(&mut self, p: ProcId, off: usize) {
        if let Some(pr) = self.procs.get_mut(&p)
            && let Some(b) = pr.bufs.remove(&off)
            && b.is_async
        {
            pr.free_async += b.size;
        }
    }

    /// Drops the references held by the objects in a buffer
    /// (binder_transaction_buffer_release). `upto` limits it to the first
    /// objects of a transaction that failed half way.
    fn buffer_release<H: Host<Fd = F>>(
        &mut self,
        host: &mut H,
        p: ProcId,
        off: usize,
        upto: Option<usize>,
    ) {
        let Some(b) = self.procs.get(&p).and_then(|x| x.bufs.get(&off)) else {
            return;
        };
        let (data_size, n, target) = (
            b.data_size,
            b.offsets_size / self.off_entry(),
            b.target_node,
        );
        let obj = self.obj_size();
        if let Some(t) = target {
            self.dec_node(t, true, false);
        }
        let offs = off + align8(data_size);
        for i in 0..n.min(upto.unwrap_or(usize::MAX)) {
            let mem = host.buf(p);
            let o = self.off_at(mem, offs, i);
            // PTR and FDA objects hold no references; FDA descriptors are
            // the receiving shim's to close.
            if o > data_size.saturating_sub(obj) || data_size < obj {
                continue;
            }
            let (ty, val) = (u32le(mem, off + o), self.obj_vals(mem, off + o).0);
            match ty {
                TYPE_BINDER | TYPE_WEAK_BINDER => {
                    if let Some(&node) = self.procs.get(&p).and_then(|x| x.nodes.get(&val)) {
                        self.dec_node(node, ty == TYPE_BINDER, false);
                    }
                }
                TYPE_HANDLE | TYPE_WEAK_HANDLE => {
                    if let Some(r) = self.get_ref(p, val as u32) {
                        self.dec_ref(r, ty == TYPE_HANDLE);
                    }
                }
                _ => {}
            }
        }
    }

    // -----------------------------------------------------------------------
    // Transactions
    // -----------------------------------------------------------------------

    fn pop_txn(&mut self, target: Option<(ProcId, i32)>, t: Id) {
        let from_parent = self.txns.get(&t).and_then(|x| x.from_parent);
        if let Some(tt) = target
            && let Some(th) = self.th_opt(tt)
        {
            th.stack = from_parent;
        }
        if let Some(txn) = self.txns.remove(&t)
            && let Some((bp, off)) = txn.buffer
            && let Some(b) = self.procs.get_mut(&bp).and_then(|x| x.bufs.get_mut(&off))
        {
            b.txn = None;
        }
    }

    fn send_failed_reply(&mut self, mut t: Id, code: u32) {
        loop {
            let Some(txn) = self.txns.get(&t) else {
                return;
            };
            let (from, next) = (txn.from, txn.from_parent);
            if let Some(ft) = from {
                if let Some(th) = self.th_opt(ft) {
                    if th.return_error != BR_OK && th.return_error2 == BR_OK {
                        th.return_error2 = th.return_error;
                        th.return_error = BR_OK;
                    }
                    if th.return_error == BR_OK {
                        self.pop_txn(Some(ft), t);
                        self.th(ft.0, ft.1).return_error = code;
                        self.mark(ft.0);
                    }
                } else {
                    self.pop_txn(None, t);
                }
                return;
            }
            self.pop_txn(None, t);
            match next {
                Some(n) => t = n,
                None => return,
            }
        }
    }

    fn transaction<H: Host<Fd = F>>(
        &mut self,
        host: &mut H,
        p: ProcId,
        tid: i32,
        euid: u32,
        tr: &[u8],
        reply: bool,
        extra_size: u64,
    ) {
        let handle = u32le(tr, TR_TARGET);
        let (code, flags) = (u32le(tr, TR_CODE), u32le(tr, TR_FLAGS));
        let (data_size, offsets_size) = (u64le(tr, TR_DATA_SIZE), u64le(tr, TR_OFFSETS_SIZE));
        let (data_ptr, offsets_ptr) = (u64le(tr, TR_DATA_PTR), u64le(tr, TR_OFFSETS_PTR));
        let oneway = flags & TF_ONE_WAY != 0;
        let sender_pid = self.procs[&p].pid;

        let mut in_reply_to: Option<Id> = None;
        let mut target_thread: Option<(ProcId, i32)> = None;
        let mut target_node: Option<Id> = None;

        // Who receives it?
        let target: Result<ProcId, u32> = 'r: {
            if reply {
                let Some(t) = self.th(p, tid).stack else {
                    break 'r Err(BR_FAILED_REPLY);
                };
                let txn = &self.txns[&t];
                if txn.to_proc != Some(p) || txn.to_thread != Some(tid) {
                    break 'r Err(BR_FAILED_REPLY);
                }
                let (to_parent, from) = (txn.to_parent, txn.from);
                self.th(p, tid).stack = to_parent;
                in_reply_to = Some(t);
                let Some(ft) = from else {
                    break 'r Err(BR_DEAD_REPLY);
                };
                if self.th_opt(ft).is_none_or(|x| x.stack != Some(t)) {
                    in_reply_to = None;
                    break 'r Err(BR_FAILED_REPLY);
                }
                target_thread = Some(ft);
                Ok(ft.0)
            } else {
                let node = if handle != 0 {
                    match self.get_ref(p, handle) {
                        Some(r) => self.refs[&r].node,
                        None => break 'r Err(BR_FAILED_REPLY),
                    }
                } else {
                    match self.ctx_mgr {
                        Some(n) => n,
                        None => break 'r Err(BR_DEAD_REPLY),
                    }
                };
                target_node = Some(node);
                let Some(tp) = self.nodes[&node].proc else {
                    break 'r Err(BR_DEAD_REPLY);
                };
                if !oneway && let Some(top) = self.th(p, tid).stack {
                    if self.txns[&top].to_thread != Some(tid) {
                        break 'r Err(BR_FAILED_REPLY);
                    }
                    // A thread up the call chain that belongs to the target
                    // process and waits for us handles the nested call.
                    let mut cur = Some(top);
                    while let Some(c) = cur {
                        let x = &self.txns[&c];
                        if let Some(f) = x.from
                            && f.0 == tp
                        {
                            target_thread = Some(f);
                        }
                        cur = x.from_parent;
                    }
                }
                Ok(tp)
            }
        };

        let result: Result<(), u32> = 'r: {
            let tp = match target {
                Ok(tp) => tp,
                Err(e) => break 'r Err(e),
            };
            if self.trace {
                eprintln!(
                    "binder: {}:{} -> {}{} code {} flags {:#x} data {} objs {}{}",
                    sender_pid,
                    tid,
                    self.procs.get(&tp).map_or(0, |x| x.pid),
                    target_thread.map_or(String::new(), |t| format!(":{}", t.1)),
                    code,
                    flags,
                    data_size,
                    offsets_size / self.off_entry() as u64,
                    if reply { " (reply)" } else { "" },
                );
            }
            let (Ok(dsz), Ok(osz), Ok(esz)) = (
                usize::try_from(data_size),
                usize::try_from(offsets_size),
                usize::try_from(extra_size),
            ) else {
                break 'r Err(BR_FAILED_REPLY);
            };
            if !esz.is_multiple_of(8) {
                break 'r Err(BR_FAILED_REPLY);
            }
            // The sender's security context goes at the end of the buffer,
            // after the scatter-gather area, as in Linux. There is no real
            // one: every guest process has the context the fake selinuxfs
            // gives (nb-shim fs.rs), which allows everything.
            let secctx = target_node
                .filter(|n| self.nodes[n].txn_security_ctx)
                .map(|_| SECCTX);
            let ssz = secctx.map_or(0, |s| align8(s.len()));
            let Some(off) = self.alloc_buf(tp, dsz, osz, esz + ssz, !reply && oneway) else {
                break 'r Err(BR_FAILED_REPLY);
            };
            if let Some(s) = secctx {
                let at = off + align8(dsz) + align8(osz) + esz;
                let mem = host.buf(tp);
                mem[at..at + s.len()].copy_from_slice(s);
                let b = self.procs.get_mut(&tp).unwrap().bufs.get_mut(&off).unwrap();
                b.secctx = Some(at - off);
            }
            let id = self.id();
            self.txns.insert(
                id,
                Txn {
                    from: (!reply && !oneway).then_some((p, tid)),
                    from_parent: None,
                    to_proc: Some(tp),
                    to_thread: target_thread.map(|t| t.1),
                    to_parent: None,
                    buffer: Some((tp, off)),
                    code,
                    flags,
                    sender_euid: euid,
                    sender_pid,
                    fds: Vec::new(),
                },
            );
            {
                let b = self.procs.get_mut(&tp).unwrap().bufs.get_mut(&off).unwrap();
                b.txn = Some(id);
                b.target_node = target_node;
            }
            if let Some(n) = target_node {
                self.inc_node(n, true, false, None);
            }

            let mut done = 0;
            // Where the objects were refused (a source line), for --trace-binder.
            let mut why = 0u32;
            let objects: Result<(), u32> = 'o: {
                let offs = off + align8(dsz);
                if !host.copy_in(sender_pid, data_ptr, tp, off, dsz)
                    || !host.copy_in(sender_pid, offsets_ptr, tp, offs, osz)
                    || !osz.is_multiple_of(self.off_entry())
                {
                    {
                        why = line!();
                        break 'o Err(BR_FAILED_REPLY);
                    };
                }
                if self.trace && osz > 0 {
                    let mem = host.buf(tp);
                    let v: Vec<usize> = (0..osz / self.off_entry())
                        .map(|i| self.off_at(mem, offs, i))
                        .collect();
                    eprintln!(
                        "binder:   to {} buf {off:#x} data {data_ptr:#x} offsets {offsets_ptr:#x} extra {esz} -> {v:?}",
                        self.procs[&tp].pid
                    );
                }
                let mut min = 0usize;
                // The scatter-gather area (Linux 4.14), after the offsets:
                // where PTR objects' buffers are copied.
                let tbase = self.procs[&tp].map_base;
                let sg_end = offs + align8(osz) + esz;
                let mut sg = offs + align8(osz);
                // Data offsets of the objects so far: a PTR or FDA names its
                // parent by index.
                let mut seen: Vec<usize> = Vec::new();
                let allowed_fds = match (in_reply_to, target_node) {
                    (Some(t), _) => self.txns[&t].flags & TF_ACCEPT_FDS != 0,
                    (None, Some(n)) => self.nodes[&n].accept_fds,
                    _ => false,
                };
                for i in 0..osz / self.off_entry() {
                    let o = self.off_at(host.buf(tp), offs, i);
                    if dsz < 4 || o > dsz - 4 || o < min || !o.is_multiple_of(4) {
                        {
                            why = line!();
                            break 'o Err(BR_FAILED_REPLY);
                        };
                    }
                    // Protocol 7 has neither PTR nor FDA objects.
                    let size = match u32le(host.buf(tp), off + o) {
                        TYPE_PTR if !self.narrow => PTR_SIZE,
                        TYPE_FDA if !self.narrow => FDA_SIZE,
                        _ => self.obj_size(),
                    };
                    if o + size > dsz {
                        {
                            why = line!();
                            break 'o Err(BR_FAILED_REPLY);
                        };
                    }
                    min = o + size;
                    let at = off + o;
                    let mem = host.buf(tp);
                    let (ty, oflags) = (u32le(mem, at), u32le(mem, at + 4));
                    let (val, cookie) = self.obj_vals(mem, at);
                    // The buffer of the PTR object a PTR or FDA names as its
                    // parent: its offset in the receive mapping and length.
                    let parent = |mem: &[u8], idx: u64| -> Option<(usize, usize)> {
                        let po = off + *seen.get(usize::try_from(idx).ok()?)?;
                        if u32le(mem, po) != TYPE_PTR {
                            return None;
                        }
                        let addr = u64le(mem, po + 8).checked_sub(tbase)? as usize;
                        Some((addr, u64le(mem, po + 16) as usize))
                    };
                    if ty == TYPE_PTR && !self.narrow {
                        let (buffer, length) = (val, cookie as usize);
                        let (pidx, poff) = (u64le(mem, at + 24), u64le(mem, at + 32) as usize);
                        if length > sg_end - sg || !host.copy_in(sender_pid, buffer, tp, sg, length)
                        {
                            {
                                why = line!();
                                break 'o Err(BR_FAILED_REPLY);
                            };
                        }
                        let addr = tbase + sg as u64;
                        let mem = host.buf(tp);
                        mem[at + 8..at + 16].copy_from_slice(&addr.to_le_bytes());
                        if oflags & PTR_HAS_PARENT != 0 {
                            let Some((pb, plen)) = parent(mem, pidx) else {
                                {
                                    why = line!();
                                    break 'o Err(BR_FAILED_REPLY);
                                };
                            };
                            if poff.checked_add(8).is_none_or(|e| e > plen) {
                                {
                                    why = line!();
                                    break 'o Err(BR_FAILED_REPLY);
                                };
                            }
                            mem[pb + poff..pb + poff + 8].copy_from_slice(&addr.to_le_bytes());
                        }
                        sg += align8(length);
                        seen.push(o);
                        done += 1;
                        continue;
                    }
                    if ty == TYPE_FDA && !self.narrow {
                        let (num, pidx, poff) =
                            (val as usize, cookie, u64le(mem, at + 24) as usize);
                        let Some((pb, plen)) = parent(mem, pidx) else {
                            {
                                why = line!();
                                break 'o Err(BR_FAILED_REPLY);
                            };
                        };
                        let have = self.txns[&id].fds.len();
                        if !allowed_fds
                            || num > MAX_FDS - have
                            || !poff.is_multiple_of(4)
                            || poff.checked_add(num * 4).is_none_or(|e| e > plen)
                        {
                            {
                                why = line!();
                                break 'o Err(BR_FAILED_REPLY);
                            };
                        }
                        for k in 0..num {
                            let pos = pb + poff + 4 * k;
                            let sender_fd = u32le(host.buf(tp), pos);
                            let Some(fd) = host.take_fd(sender_fd) else {
                                {
                                    why = line!();
                                    break 'o Err(BR_FAILED_REPLY);
                                };
                            };
                            // The receiving shim stores the new number here,
                            // and closes it when the buffer is freed.
                            self.txns
                                .get_mut(&id)
                                .unwrap()
                                .fds
                                .push((pos as u32 | FIX_CLOSE_ON_FREE, fd));
                        }
                        seen.push(o);
                        done += 1;
                        continue;
                    }
                    seen.push(o);
                    // What the receiver will see in place of the object.
                    let (nty, nval, ncookie);
                    match ty {
                        TYPE_BINDER | TYPE_WEAK_BINDER => {
                            let node = match self.procs[&p].nodes.get(&val) {
                                Some(&n) => n,
                                None => {
                                    let n = self.new_node(p, val, cookie);
                                    let nd = self.nodes.get_mut(&n).unwrap();
                                    nd.accept_fds = oflags & FLAG_ACCEPTS_FDS != 0;
                                    nd.txn_security_ctx = oflags & FLAG_TXN_SECURITY_CTX != 0;
                                    n
                                }
                            };
                            if self.nodes[&node].cookie != cookie {
                                {
                                    why = line!();
                                    break 'o Err(BR_FAILED_REPLY);
                                };
                            }
                            let r = self.get_ref_for_node(tp, node);
                            let strong = ty == TYPE_BINDER;
                            nty = if strong {
                                TYPE_HANDLE
                            } else {
                                TYPE_WEAK_HANDLE
                            };
                            nval = self.refs[&r].desc as u64;
                            ncookie = 0;
                            self.inc_ref(r, strong, Some(ListId::Thread(p, tid)));
                        }
                        TYPE_HANDLE | TYPE_WEAK_HANDLE => {
                            let Some(r) = self.get_ref(p, val as u32) else {
                                {
                                    why = line!();
                                    break 'o Err(BR_FAILED_REPLY);
                                };
                            };
                            let node = self.refs[&r].node;
                            let strong = ty == TYPE_HANDLE;
                            if self.nodes[&node].proc == Some(tp) {
                                nty = if strong {
                                    TYPE_BINDER
                                } else {
                                    TYPE_WEAK_BINDER
                                };
                                nval = self.nodes[&node].ptr;
                                ncookie = self.nodes[&node].cookie;
                                self.inc_node(node, strong, false, None);
                            } else {
                                let nr = self.get_ref_for_node(tp, node);
                                nty = ty;
                                nval = self.refs[&nr].desc as u64;
                                ncookie = cookie;
                                self.inc_ref(nr, strong, None);
                            }
                        }
                        TYPE_FD => {
                            let fds = &mut self.txns.get_mut(&id).unwrap().fds;
                            if !allowed_fds || fds.len() >= MAX_FDS {
                                {
                                    why = line!();
                                    break 'o Err(BR_FAILED_REPLY);
                                };
                            }
                            let Some(fd) = host.take_fd(val as u32) else {
                                {
                                    why = line!();
                                    break 'o Err(BR_FAILED_REPLY);
                                };
                            };
                            // The receiving shim stores the new number here.
                            fds.push(((at + 8) as u32, fd));
                            (nty, nval, ncookie) = (ty, 0, cookie);
                        }
                        _ => {
                            why = line!();
                            break 'o Err(BR_FAILED_REPLY);
                        }
                    }
                    let narrow = self.narrow;
                    let mem = host.buf(tp);
                    if narrow {
                        mem[at..at + 4].copy_from_slice(&nty.to_le_bytes());
                        mem[at + 8..at + 12].copy_from_slice(&(nval as u32).to_le_bytes());
                        mem[at + 12..at + 16].copy_from_slice(&(ncookie as u32).to_le_bytes());
                    } else {
                        mem[at..at + 4].copy_from_slice(&nty.to_le_bytes());
                        mem[at + 8..at + 16].copy_from_slice(&nval.to_le_bytes());
                        mem[at + 16..at + 24].copy_from_slice(&ncookie.to_le_bytes());
                    }
                    done += 1;
                }
                Ok(())
            };
            if let Err(e) = objects {
                if self.trace {
                    eprintln!("binder:   object {done} refused (lib.rs line {why})");
                }
                self.buffer_release(host, tp, off, Some(done));
                self.free_buf(tp, off);
                self.txns.remove(&id);
                break 'r Err(e);
            }

            let mut list = match target_thread {
                Some(t) => ListId::Thread(t.0, t.1),
                None => ListId::Proc(tp),
            };
            if reply {
                self.pop_txn(target_thread, in_reply_to.unwrap());
            } else if !oneway {
                let top = self.th(p, tid).stack.replace(id);
                self.txns.get_mut(&id).unwrap().from_parent = top;
            } else {
                let n = self.nodes.get_mut(&target_node.unwrap()).unwrap();
                if n.has_async {
                    list = ListId::Async(target_node.unwrap());
                } else {
                    n.has_async = true;
                }
            }
            self.push(list, Work::Txn(id));
            if reply || oneway {
                self.push(ListId::Thread(p, tid), Work::TxnComplete);
            } else {
                // The caller learns of it together with the reply: one
                // read instead of two (Linux 4.14 and later).
                self.push_deferred(p, tid, Work::TxnComplete);
            }
            Ok(())
        };

        if let Err(e) = result {
            if self.trace {
                eprintln!("binder: {sender_pid}:{tid} transaction failed ({e:#x})");
            }
            if let Some(t) = in_reply_to {
                self.th(p, tid).return_error = BR_TRANSACTION_COMPLETE;
                self.send_failed_reply(t, e);
            } else {
                self.th(p, tid).return_error = e;
            }
        }
    }

    // -----------------------------------------------------------------------
    // binder_thread_write
    // -----------------------------------------------------------------------

    /// Returns the number of bytes consumed and the ioctl status.
    fn thread_write<H: Host<Fd = F>>(
        &mut self,
        host: &mut H,
        p: ProcId,
        tid: i32,
        euid: u32,
        w: &[u8],
    ) -> (usize, i32) {
        let mut pos = 0;
        while pos < w.len() && self.th(p, tid).return_error == BR_OK {
            if pos + 4 > w.len() {
                return (pos, -EFAULT);
            }
            let cmd = u32le(w, pos);
            let sz = ((cmd >> 16) & 0x3fff) as usize;
            if pos + 4 + sz > w.len() {
                return (pos, -EFAULT);
            }
            let arg = &w[pos + 4..pos + 4 + sz];
            let me = ListId::Thread(p, tid);
            let looper = self.th(p, tid).looper & (LOOPER_REGISTERED | LOOPER_ENTERED) != 0;
            match cmd {
                BC_INCREFS | BC_ACQUIRE | BC_RELEASE | BC_DECREFS => {
                    let h = u32le(arg, 0);
                    let take = cmd == BC_INCREFS || cmd == BC_ACQUIRE;
                    let r = match self.ctx_mgr {
                        Some(c) if h == 0 && take => Some(self.get_ref_for_node(p, c)),
                        _ => self.get_ref(p, h),
                    };
                    if let Some(r) = r {
                        match cmd {
                            BC_INCREFS => self.inc_ref(r, false, None),
                            BC_ACQUIRE => self.inc_ref(r, true, None),
                            BC_RELEASE => self.dec_ref(r, true),
                            _ => self.dec_ref(r, false),
                        };
                    }
                }
                BC_INCREFS_DONE | BC_ACQUIRE_DONE => {
                    let (ptr, cookie) = (u64le(arg, 0), u64le(arg, 8));
                    let strong = cmd == BC_ACQUIRE_DONE;
                    if let Some(&n) = self.procs[&p].nodes.get(&ptr) {
                        let node = self.nodes.get_mut(&n).unwrap();
                        let pending = if strong {
                            &mut node.pending_strong
                        } else {
                            &mut node.pending_weak
                        };
                        if node.cookie == cookie && *pending {
                            *pending = false;
                            self.dec_node(n, strong, false);
                        }
                    }
                }
                BC_ATTEMPT_ACQUIRE | BC_ACQUIRE_RESULT => return (pos, -EINVAL),
                BC_FREE_BUFFER => {
                    let ptr = u64le(arg, 0);
                    let pr = &self.procs[&p];
                    let off = ptr.wrapping_sub(pr.map_base) as usize;
                    if let Some(b) = pr.bufs.get(&off)
                        && b.allow_user_free
                    {
                        let (txn, node, is_async) = (b.txn, b.target_node, b.is_async);
                        if let Some(t) = txn {
                            if let Some(t) = self.txns.get_mut(&t) {
                                t.buffer = None;
                            }
                            self.procs
                                .get_mut(&p)
                                .unwrap()
                                .bufs
                                .get_mut(&off)
                                .unwrap()
                                .txn = None;
                        }
                        if is_async
                            && let Some(n) = node
                            && let Some(nd) = self.nodes.get_mut(&n)
                        {
                            // The next one-way call to this node may run now.
                            match nd.async_todo.pop_front() {
                                Some(wk) => self.push(me, wk),
                                None => nd.has_async = false,
                            }
                        }
                        self.buffer_release(host, p, off, None);
                        self.free_buf(p, off);
                    }
                }
                BC_TRANSACTION | BC_REPLY => {
                    self.transaction(host, p, tid, euid, arg, cmd == BC_REPLY, 0);
                }
                BC_TRANSACTION_SG | BC_REPLY_SG => {
                    let extra = u64le(arg, TR_SIZE);
                    self.transaction(host, p, tid, euid, arg, cmd == BC_REPLY_SG, extra);
                }
                BC_REGISTER_LOOPER => {
                    let pr = self.procs.get_mut(&p).unwrap();
                    let mut bad = false;
                    if pr.requested_threads == 0 {
                        bad = true;
                    } else {
                        pr.requested_threads -= 1;
                        pr.requested_started += 1;
                    }
                    let th = self.th(p, tid);
                    if th.looper & LOOPER_ENTERED != 0 || bad {
                        th.looper |= LOOPER_INVALID;
                    }
                    th.looper |= LOOPER_REGISTERED;
                }
                BC_ENTER_LOOPER => {
                    let th = self.th(p, tid);
                    if th.looper & LOOPER_REGISTERED != 0 {
                        th.looper |= LOOPER_INVALID;
                    }
                    th.looper |= LOOPER_ENTERED;
                }
                BC_EXIT_LOOPER => self.th(p, tid).looper |= LOOPER_EXITED,
                BC_REQUEST_DEATH_NOTIFICATION | BC_CLEAR_DEATH_NOTIFICATION => {
                    let (h, cookie) = (u32le(arg, 0), u64le(arg, 4));
                    let target = if looper { me } else { ListId::Proc(p) };
                    if let Some(r) = self.get_ref(p, h) {
                        let (death, node) = (self.refs[&r].death, self.refs[&r].node);
                        if cmd == BC_REQUEST_DEATH_NOTIFICATION {
                            if death.is_none() {
                                let d = self.id();
                                let dead = self.nodes[&node].proc.is_none();
                                self.deaths.insert(
                                    d,
                                    Death {
                                        cookie,
                                        kind: DeathKind::Dead,
                                        queued: dead.then_some(target),
                                    },
                                );
                                self.refs.get_mut(&r).unwrap().death = Some(d);
                                if dead {
                                    self.push(target, Work::Death(d));
                                }
                            }
                        } else if let Some(d) = death
                            && self.deaths[&d].cookie == cookie
                        {
                            self.refs.get_mut(&r).unwrap().death = None;
                            let death = self.deaths.get_mut(&d).unwrap();
                            if death.queued.is_none() {
                                death.kind = DeathKind::Clear;
                                death.queued = Some(target);
                                self.push(target, Work::Death(d));
                            } else {
                                death.kind = DeathKind::DeadAndClear;
                            }
                        }
                    }
                }
                BC_DEAD_BINDER_DONE => {
                    let cookie = u64le(arg, 0);
                    let found = self
                        .deaths
                        .iter()
                        .find(|(_, d)| d.queued == Some(ListId::Delivered(p)) && d.cookie == cookie)
                        .map(|(k, _)| *k);
                    if let Some(d) = found {
                        let death = self.deaths.get_mut(&d).unwrap();
                        death.queued = None;
                        if death.kind == DeathKind::DeadAndClear {
                            let target = if looper { me } else { ListId::Proc(p) };
                            death.kind = DeathKind::Clear;
                            death.queued = Some(target);
                            self.push(target, Work::Death(d));
                        }
                    }
                }
                _ => return (pos, -EINVAL),
            }
            pos += 4 + sz;
        }
        (pos, 0)
    }

    // -----------------------------------------------------------------------
    // binder_thread_read
    // -----------------------------------------------------------------------

    fn try_read(&mut self, p: ProcId, tid: i32, avail: usize, first: bool) -> Read<F> {
        let mut out: Vec<u8> = Vec::with_capacity(96);
        let mut fds = Vec::new();
        if first {
            out.extend_from_slice(&BR_NOOP.to_le_bytes());
        }
        let me = ListId::Thread(p, tid);
        'retry: loop {
            let pr = self.procs.get_mut(&p).expect("proc exists");
            let proc_todo = !pr.todo.is_empty();
            let th = pr.threads.get_mut(&tid).expect("thread exists");
            if th.todo.is_empty() {
                th.process_todo = false;
            }
            let proc_work = th.stack.is_none() && th.todo.is_empty();
            if th.return_error != BR_OK && out.len() + 4 <= avail {
                // A deferred BR_TRANSACTION_COMPLETE queued before the
                // error goes out first, as in Linux 4.14, where the error
                // is queued behind it. Delivered after the error (say a
                // BR_DEAD_REPLY), it would reach a thread that is back in
                // its loop; libhwbinder aborts on it there.
                while matches!(th.todo.front(), Some(Work::TxnComplete)) && out.len() + 8 <= avail {
                    th.todo.pop_front();
                    out.extend_from_slice(&BR_TRANSACTION_COMPLETE.to_le_bytes());
                }
                // Other deferred work queued before the error goes out with
                // the next read.
                th.process_todo |= !th.todo.is_empty();
                if th.return_error2 != BR_OK {
                    out.extend_from_slice(&th.return_error2.to_le_bytes());
                    th.return_error2 = BR_OK;
                }
                if out.len() + 4 <= avail {
                    out.extend_from_slice(&th.return_error.to_le_bytes());
                    th.return_error = BR_OK;
                }
                break 'retry;
            }
            let has_work = th.need_return
                || if proc_work {
                    proc_todo
                } else {
                    th.process_todo
                };
            if !has_work {
                return Read::Block(proc_work);
            }
            loop {
                let pr = self.procs.get_mut(&p).unwrap();
                let th = pr.threads.get_mut(&tid).unwrap();
                let (list, w) = if let Some(&w) = th.todo.front() {
                    (me, w)
                } else if proc_work && let Some(&w) = pr.todo.front() {
                    (ListId::Proc(p), w)
                } else {
                    if first && out.len() == 4 && !th.need_return {
                        continue 'retry;
                    }
                    break 'retry;
                };
                // Room for the largest item, BR_TRANSACTION_SEC_CTX.
                if avail - out.len() < TR_SIZE + 8 + 4 {
                    break 'retry;
                }
                match w {
                    Work::TxnComplete => {
                        self.list(list).unwrap().pop_front();
                        out.extend_from_slice(&BR_TRANSACTION_COMPLETE.to_le_bytes());
                    }
                    Work::Node(n) => {
                        let Some(node) = self.nodes.get_mut(&n) else {
                            self.list(list).unwrap().pop_front();
                            continue;
                        };
                        let strong = node.internal_strong > 0 || node.local_strong > 0;
                        let weak = !node.refs.is_empty() || node.local_weak > 0 || strong;
                        let cmd = if weak && !node.has_weak {
                            node.has_weak = true;
                            node.pending_weak = true;
                            node.local_weak += 1;
                            BR_INCREFS
                        } else if strong && !node.has_strong {
                            node.has_strong = true;
                            node.pending_strong = true;
                            node.local_strong += 1;
                            BR_ACQUIRE
                        } else if !strong && node.has_strong {
                            node.has_strong = false;
                            BR_RELEASE
                        } else if !weak && node.has_weak {
                            node.has_weak = false;
                            BR_DECREFS
                        } else {
                            BR_NOOP
                        };
                        if cmd != BR_NOOP {
                            // The work stays queued: the next round decides
                            // whether more has to be said about this node.
                            out.extend_from_slice(&cmd.to_le_bytes());
                            out.extend_from_slice(&node.ptr.to_le_bytes());
                            out.extend_from_slice(&node.cookie.to_le_bytes());
                        } else {
                            node.queued = None;
                            let (ptr, gone) = (node.ptr, !weak && !strong);
                            self.list(list).unwrap().pop_front();
                            if gone {
                                let pr = self.procs.get_mut(&p).unwrap();
                                if pr.nodes.get(&ptr) == Some(&n) {
                                    pr.nodes.remove(&ptr);
                                }
                                self.nodes.remove(&n);
                            }
                        }
                    }
                    Work::Death(d) => {
                        self.list(list).unwrap().pop_front();
                        let Some(death) = self.deaths.get_mut(&d) else {
                            continue;
                        };
                        let clear = death.kind == DeathKind::Clear;
                        let cmd = if clear {
                            BR_CLEAR_DEATH_NOTIFICATION_DONE
                        } else {
                            BR_DEAD_BINDER
                        };
                        out.extend_from_slice(&cmd.to_le_bytes());
                        out.extend_from_slice(&death.cookie.to_le_bytes());
                        if clear {
                            self.deaths.remove(&d);
                        } else {
                            death.queued = Some(ListId::Delivered(p));
                            break 'retry;
                        }
                    }
                    Work::Txn(t) => {
                        self.list(list).unwrap().pop_front();
                        let Some(txn) = self.txns.get_mut(&t) else {
                            continue;
                        };
                        let Some((bp, off)) = txn.buffer else {
                            self.txns.remove(&t);
                            continue;
                        };
                        let pr = self.procs.get_mut(&bp).unwrap();
                        let base = pr.map_base;
                        let b = pr.bufs.get_mut(&off).unwrap();
                        b.allow_user_free = true;
                        let (dsz, osz, target) = (b.data_size, b.offsets_size, b.target_node);
                        let secctx = b.secctx;
                        let (cmd, ptr, cookie) = match target.and_then(|n| self.nodes.get(&n)) {
                            Some(n) if secctx.is_some() => {
                                (BR_TRANSACTION_SEC_CTX, n.ptr, n.cookie)
                            }
                            Some(n) => (BR_TRANSACTION, n.ptr, n.cookie),
                            None if target.is_some() => (BR_TRANSACTION, 0, 0),
                            None => (BR_REPLY, 0, 0),
                        };
                        let sender_pid = if txn.from.is_some() {
                            txn.sender_pid
                        } else {
                            0
                        };
                        out.extend_from_slice(&cmd.to_le_bytes());
                        out.extend_from_slice(&ptr.to_le_bytes());
                        out.extend_from_slice(&cookie.to_le_bytes());
                        out.extend_from_slice(&txn.code.to_le_bytes());
                        out.extend_from_slice(&txn.flags.to_le_bytes());
                        out.extend_from_slice(&sender_pid.to_le_bytes());
                        out.extend_from_slice(&txn.sender_euid.to_le_bytes());
                        out.extend_from_slice(&(dsz as u64).to_le_bytes());
                        out.extend_from_slice(&(osz as u64).to_le_bytes());
                        let data = base + off as u64;
                        out.extend_from_slice(&data.to_le_bytes());
                        out.extend_from_slice(&(data + align8(dsz) as u64).to_le_bytes());
                        if cmd == BR_TRANSACTION_SEC_CTX {
                            let s = data + secctx.unwrap_or(0) as u64;
                            out.extend_from_slice(&s.to_le_bytes());
                        }
                        fds = std::mem::take(&mut txn.fds);
                        if cmd != BR_REPLY && txn.flags & TF_ONE_WAY == 0 {
                            txn.to_thread = Some(tid);
                            let th = self.th(p, tid);
                            let top = th.stack.replace(t);
                            self.txns.get_mut(&t).unwrap().to_parent = top;
                        } else {
                            self.txns.remove(&t);
                            self.procs
                                .get_mut(&bp)
                                .unwrap()
                                .bufs
                                .get_mut(&off)
                                .unwrap()
                                .txn = None;
                        }
                        break 'retry;
                    }
                }
            }
        }
        // Ask for another pool thread when none is left idle.
        let pr = self.procs.get_mut(&p).unwrap();
        if let Some(th) = pr.threads.get_mut(&tid)
            && th.todo.is_empty()
        {
            th.process_todo = false;
        }
        let looper = pr.threads[&tid].looper & (LOOPER_REGISTERED | LOOPER_ENTERED) != 0;
        if first
            && pr.requested_threads + pr.ready_threads == 0
            && pr.requested_started < pr.max_threads
            && looper
        {
            pr.requested_threads += 1;
            out[..4].copy_from_slice(&BR_SPAWN_LOOPER.to_le_bytes());
        }
        Read::Data(out, fds)
    }

    /// Completes the reads of waiting threads that now have something to
    /// deliver (the driver's wake-ups).
    fn flush(&mut self) {
        while let Some(p) = self.dirty.pop_first() {
            let Some(pr) = self.procs.get(&p) else {
                continue;
            };
            let waiting: Vec<i32> = pr
                .threads
                .iter()
                .filter(|(_, t)| t.pending.is_some())
                .map(|(k, _)| *k)
                .collect();
            for tid in waiting {
                let pend = self.th(p, tid).pending.take().unwrap();
                if pend.proc_work {
                    self.procs.get_mut(&p).unwrap().ready_threads -= 1;
                }
                match self.try_read(p, tid, pend.avail, pend.first) {
                    Read::Data(data, fds) => self.out.push(Completion {
                        proc: p,
                        tid,
                        status: 0,
                        write_consumed: pend.write_consumed,
                        data,
                        fds,
                    }),
                    Read::Block(proc_work) => {
                        self.th(p, tid).pending = Some(Pending { proc_work, ..pend });
                        if proc_work {
                            self.procs.get_mut(&p).unwrap().ready_threads += 1;
                        }
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Death (binder_free_thread, binder_node_release, binder_release_work)
    // -----------------------------------------------------------------------

    fn free_thread(&mut self, p: ProcId, tid: i32) {
        let Some(th) = self.procs.get_mut(&p).and_then(|x| x.threads.remove(&tid)) else {
            return;
        };
        if th.pending.is_some_and(|x| x.proc_work) {
            self.procs.get_mut(&p).unwrap().ready_threads -= 1;
        }
        let mut send_reply = None;
        let mut cur = th.stack;
        if let Some(t) = cur
            && let Some(x) = self.txns.get(&t)
            && x.to_proc == Some(p)
            && x.to_thread == Some(tid)
        {
            send_reply = Some(t);
        }
        while let Some(t) = cur {
            let Some(x) = self.txns.get_mut(&t) else {
                break;
            };
            if x.to_proc == Some(p) && x.to_thread == Some(tid) {
                x.to_proc = None;
                x.to_thread = None;
                cur = x.to_parent;
                if let Some((bp, off)) = x.buffer.take()
                    && let Some(b) = self.procs.get_mut(&bp).and_then(|y| y.bufs.get_mut(&off))
                {
                    b.txn = None;
                }
            } else if x.from == Some((p, tid)) {
                x.from = None;
                cur = x.from_parent;
            } else {
                break;
            }
        }
        if let Some(t) = send_reply {
            self.send_failed_reply(t, BR_DEAD_REPLY);
        }
        self.release_work(th.todo);
    }

    fn release_work(&mut self, list: VecDeque<Work>) {
        for w in list {
            match w {
                Work::Txn(t) => {
                    let Some(x) = self.txns.get(&t) else {
                        continue;
                    };
                    let expects_reply = x.flags & TF_ONE_WAY == 0
                        && x.buffer
                            .and_then(|(bp, off)| self.procs.get(&bp)?.bufs.get(&off))
                            .is_some_and(|b| b.target_node.is_some());
                    if expects_reply {
                        self.send_failed_reply(t, BR_DEAD_REPLY);
                    } else {
                        self.pop_txn(None, t);
                    }
                }
                Work::TxnComplete => {}
                Work::Node(n) => {
                    if let Some(node) = self.nodes.get_mut(&n) {
                        node.queued = None;
                    }
                }
                Work::Death(d) => {
                    if let Some(death) = self.deaths.get_mut(&d) {
                        if death.kind == DeathKind::Dead {
                            death.queued = None;
                        } else {
                            self.deaths.remove(&d);
                        }
                    }
                }
            }
        }
    }

    fn node_release(&mut self, id: Id) {
        let Some(n) = self.nodes.get_mut(&id) else {
            return;
        };
        let queued = n.queued.take();
        let pending = std::mem::take(&mut n.async_todo);
        let refs = n.refs.clone();
        if let Some(q) = queued {
            self.unqueue(q, Work::Node(id));
        }
        self.release_work(pending);
        if refs.is_empty() {
            self.nodes.remove(&id);
            return;
        }
        let n = self.nodes.get_mut(&id).unwrap();
        n.proc = None;
        n.local_strong = 0;
        n.local_weak = 0;
        for r in refs {
            let Some(rf) = self.refs.get(&r) else {
                continue;
            };
            let (owner, death) = (rf.proc, rf.death);
            if let Some(d) = death
                && let Some(dd) = self.deaths.get_mut(&d)
                && dd.queued.is_none()
            {
                dd.kind = DeathKind::Dead;
                dd.queued = Some(ListId::Proc(owner));
                self.push(ListId::Proc(owner), Work::Death(d));
            }
        }
    }
}

#[cfg(test)]
mod tests;

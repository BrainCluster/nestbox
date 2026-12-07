use super::*;

const BASE: u64 = 0x7000_0000;
const MAP: usize = 64 * 1024;

#[derive(Default)]
struct Fake {
    /// Guest memory per pid, addressed from 0.
    mem: HashMap<i32, Vec<u8>>,
    bufs: HashMap<ProcId, Vec<u8>>,
}

impl Host for Fake {
    type Fd = u32;
    fn copy_in(&mut self, from_pid: i32, addr: u64, to: ProcId, off: usize, len: usize) -> bool {
        let Some(src) = self.mem.get(&from_pid) else {
            return false;
        };
        let a = addr as usize;
        if a.checked_add(len).is_none_or(|end| end > src.len()) {
            return false;
        }
        self.bufs.get_mut(&to).unwrap()[off..off + len].copy_from_slice(&src[a..a + len]);
        true
    }
    fn buf(&mut self, p: ProcId) -> &mut [u8] {
        self.bufs.get_mut(&p).unwrap()
    }
    fn take_fd(&mut self, fd: u32) -> Option<u32> {
        (fd < 100).then_some(fd + 1000)
    }
}

/// A completion: process, thread, status, decoded read data, descriptors.
type Done = (ProcId, i32, i32, Vec<Br>, Vec<(u32, u32)>);

struct World {
    b: Binder<u32>,
    h: Fake,
}

/// One decoded command from a read buffer.
#[derive(Debug, PartialEq, Clone)]
enum Br {
    Simple(u32),
    Ptr(u32, u64, u64),
    Death(u32, u64),
    Txn {
        cmd: u32,
        ptr: u64,
        cookie: u64,
        code: u32,
        pid: i32,
        euid: u32,
        data: Vec<u8>,
        offsets: Vec<u64>,
        buffer: u64,
        /// The security context of `BR_TRANSACTION_SEC_CTX`, NUL included.
        secctx: Option<Vec<u8>>,
    },
}

impl World {
    fn new() -> Self {
        World {
            b: Binder::new(),
            h: Fake::default(),
        }
    }

    fn proc(&mut self, pid: i32) -> ProcId {
        let p = self.b.open(pid);
        self.h.mem.insert(pid, Vec::new());
        self.h.bufs.insert(p, vec![0; MAP]);
        assert_eq!(self.b.set_map(p, BASE, MAP), 0);
        p
    }

    /// Stores bytes in the guest memory of `pid` and returns their address.
    fn put(&mut self, pid: i32, bytes: &[u8]) -> u64 {
        let m = self.h.mem.get_mut(&pid).unwrap();
        let at = m.len();
        m.extend_from_slice(bytes);
        at as u64
    }

    fn txn(
        &mut self,
        pid: i32,
        cmd: u32,
        handle: u32,
        code: u32,
        flags: u32,
        data: &[u8],
        offsets: &[u64],
    ) -> Vec<u8> {
        let d = self.put(pid, data);
        let ob: Vec<u8> = offsets.iter().flat_map(|o| o.to_le_bytes()).collect();
        let o = self.put(pid, &ob);
        let mut w = cmd.to_le_bytes().to_vec();
        w.extend_from_slice(&(handle as u64).to_le_bytes());
        w.extend_from_slice(&0u64.to_le_bytes());
        w.extend_from_slice(&code.to_le_bytes());
        w.extend_from_slice(&flags.to_le_bytes());
        w.extend_from_slice(&[0; 8]);
        w.extend_from_slice(&(data.len() as u64).to_le_bytes());
        w.extend_from_slice(&(ob.len() as u64).to_le_bytes());
        w.extend_from_slice(&d.to_le_bytes());
        w.extend_from_slice(&o.to_le_bytes());
        w
    }

    /// Writes `w`, reads, and returns what completed for anyone.
    fn wr(&mut self, p: ProcId, tid: i32, w: &[u8]) -> Vec<Done> {
        self.b
            .write_read(&mut self.h, p, tid, 1000 + tid as u32, w, 0, 256, 0);
        self.done()
    }

    /// A new pool thread starts waiting. The first ioctl of a thread never
    /// blocks (the driver's NEED_RETURN), so it takes two.
    fn enter(&mut self, p: ProcId, tid: i32) {
        let r = self.wr(p, tid, &BC_ENTER_LOOPER.to_le_bytes());
        assert_eq!(only(&r).3, vec![Br::Simple(BR_NOOP)]);
        assert!(self.wr(p, tid, &[]).is_empty());
    }

    /// Writes `w` without reading.
    fn w(&mut self, p: ProcId, tid: i32, w: &[u8]) {
        self.b.write_read(&mut self.h, p, tid, 0, w, 0, 0, 0);
        let r = self.done();
        assert!(r.iter().any(|x| x.0 == p && x.1 == tid && x.2 == 0));
    }

    fn done(&mut self) -> Vec<Done> {
        let mut out = Vec::new();
        for c in self.b.take_completions() {
            let cmds = self.decode(c.proc, &c.data);
            out.push((c.proc, c.tid, c.status, cmds, c.fds));
        }
        out
    }

    fn decode(&self, p: ProcId, d: &[u8]) -> Vec<Br> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < d.len() {
            let cmd = u32le(d, i);
            let sz = ((cmd >> 16) & 0x3fff) as usize;
            let a = &d[i + 4..i + 4 + sz];
            out.push(match cmd {
                BR_TRANSACTION | BR_TRANSACTION_SEC_CTX | BR_REPLY => {
                    let (ds, os) = (
                        u64le(a, TR_DATA_SIZE) as usize,
                        u64le(a, TR_OFFSETS_SIZE) as usize,
                    );
                    let buffer = u64le(a, TR_DATA_PTR);
                    let (bo, oo) = (
                        (buffer - BASE) as usize,
                        (u64le(a, TR_OFFSETS_PTR) - BASE) as usize,
                    );
                    let mem = &self.h.bufs[&p];
                    let secctx = (cmd == BR_TRANSACTION_SEC_CTX).then(|| {
                        let at = (u64le(a, TR_SIZE) - BASE) as usize;
                        let n = mem[at..].iter().position(|&b| b == 0).unwrap();
                        mem[at..=at + n].to_vec()
                    });
                    Br::Txn {
                        cmd,
                        ptr: u64le(a, TR_TARGET),
                        cookie: u64le(a, TR_COOKIE),
                        code: u32le(a, TR_CODE),
                        pid: u32le(a, TR_SENDER_PID) as i32,
                        euid: u32le(a, TR_SENDER_EUID),
                        data: mem[bo..bo + ds].to_vec(),
                        offsets: (0..os / 8).map(|k| u64le(mem, oo + k * 8)).collect(),
                        buffer,
                        secctx,
                    }
                }
                BR_INCREFS | BR_ACQUIRE | BR_RELEASE | BR_DECREFS => {
                    Br::Ptr(cmd, u64le(a, 0), u64le(a, 8))
                }
                BR_DEAD_BINDER | BR_CLEAR_DEATH_NOTIFICATION_DONE => Br::Death(cmd, u64le(a, 0)),
                _ => Br::Simple(cmd),
            });
            i += 4 + sz;
        }
        out
    }
}

fn obj(ty: u32, flags: u32, val: u64, cookie: u64) -> Vec<u8> {
    let mut o = ty.to_le_bytes().to_vec();
    o.extend_from_slice(&flags.to_le_bytes());
    o.extend_from_slice(&val.to_le_bytes());
    o.extend_from_slice(&cookie.to_le_bytes());
    o
}

fn cmd32(cmd: u32, v: u32) -> Vec<u8> {
    [cmd.to_le_bytes(), v.to_le_bytes()].concat()
}

fn cmd64(cmd: u32, v: u64) -> Vec<u8> {
    let mut o = cmd.to_le_bytes().to_vec();
    o.extend_from_slice(&v.to_le_bytes());
    o
}

fn ptr_cookie(cmd: u32, ptr: u64, cookie: u64) -> Vec<u8> {
    let mut o = cmd64(cmd, ptr);
    o.extend_from_slice(&cookie.to_le_bytes());
    o
}

fn death(cmd: u32, handle: u32, cookie: u64) -> Vec<u8> {
    let mut o = cmd32(cmd, handle);
    o.extend_from_slice(&cookie.to_le_bytes());
    o
}

fn only<T: Clone>(v: &[T]) -> T {
    assert_eq!(v.len(), 1, "expected exactly one completion");
    v[0].clone()
}

fn txn_of(cmds: &[Br]) -> Br {
    cmds.iter()
        .find(|c| matches!(c, Br::Txn { .. }))
        .expect("a transaction")
        .clone()
}

/// Starts a service manager (pid 10, thread 10) that waits in its loop.
fn with_manager(w: &mut World) -> ProcId {
    let sm = w.proc(10);
    assert_eq!(w.b.set_context_mgr(sm, 10), 0);
    assert_eq!(w.b.set_context_mgr(sm, 10), -EBUSY);
    let r = w.wr(sm, 10, &BC_ENTER_LOOPER.to_le_bytes());
    assert!(r.is_empty(), "the manager has nothing to read yet");
    sm
}

#[test]
fn call_and_reply() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let c = w.proc(20);

    let t = w.txn(20, BC_TRANSACTION, 0, 7, 0, b"hello", &[]);
    let r = w.wr(c, 21, &t);
    assert_eq!(r.len(), 2);
    // The caller learns its call was queued; the manager receives it.
    let caller = r.iter().find(|x| x.0 == c).unwrap();
    assert_eq!(
        caller.3,
        vec![Br::Simple(BR_NOOP), Br::Simple(BR_TRANSACTION_COMPLETE)]
    );
    let got = r.iter().find(|x| x.0 == sm).unwrap();
    let Br::Txn {
        cmd,
        code,
        pid,
        euid,
        data,
        buffer,
        ..
    } = txn_of(&got.3)
    else {
        unreachable!()
    };
    assert_eq!((cmd, code, pid, euid), (BR_TRANSACTION, 7, 20, 1021));
    assert_eq!(data, b"hello");

    // The caller now waits for the reply.
    assert!(w.wr(c, 21, &[]).is_empty());
    assert!(!w.b.poll_ready(sm) && !w.b.poll_ready(c));

    let mut reply = cmd64(BC_FREE_BUFFER, buffer);
    reply.extend(w.txn(10, BC_REPLY, 0, 0, 0, b"ok", &[]));
    let r = w.wr(sm, 10, &reply);
    let caller = r.iter().find(|x| x.0 == c).unwrap();
    let Br::Txn { cmd, data, pid, .. } = txn_of(&caller.3) else {
        unreachable!()
    };
    assert_eq!((cmd, data.as_slice(), pid), (BR_REPLY, &b"ok"[..], 0));
    let mgr = r.iter().find(|x| x.0 == sm).unwrap();
    assert_eq!(
        mgr.3,
        vec![Br::Simple(BR_NOOP), Br::Simple(BR_TRANSACTION_COMPLETE)]
    );
    assert_eq!(w.b.counts().2, 0, "no transaction left behind");

    // A second call from the same thread: its BR_TRANSACTION_COMPLETE is
    // deferred, so the caller waits and gets it with the reply.
    let Br::Txn {
        buffer: reply_buf, ..
    } = txn_of(&caller.3)
    else {
        unreachable!()
    };
    assert!(w.wr(sm, 10, &[]).is_empty(), "the manager waits again");
    let mut t = cmd64(BC_FREE_BUFFER, reply_buf);
    t.extend(w.txn(20, BC_TRANSACTION, 0, 8, 0, b"again", &[]));
    let r = w.wr(c, 21, &t);
    assert!(r.iter().all(|x| x.0 != c), "the caller waits for the reply");
    assert!(
        !w.b.poll_ready(c),
        "deferred work does not make it readable"
    );
    let got = r.iter().find(|x| x.0 == sm).unwrap();
    let Br::Txn { buffer, .. } = txn_of(&got.3) else {
        unreachable!()
    };
    let mut reply = cmd64(BC_FREE_BUFFER, buffer);
    reply.extend(w.txn(10, BC_REPLY, 0, 0, 0, b"ok2", &[]));
    let r = w.wr(sm, 10, &reply);
    let caller = r.iter().find(|x| x.0 == c).unwrap();
    assert_eq!(
        caller.3[..2],
        [Br::Simple(BR_NOOP), Br::Simple(BR_TRANSACTION_COMPLETE)]
    );
    let Br::Txn { cmd, data, .. } = txn_of(&caller.3) else {
        unreachable!()
    };
    assert_eq!((cmd, data.as_slice()), (BR_REPLY, &b"ok2"[..]));
    assert!(w.wr(c, 21, &[]).is_empty(), "nothing left for the caller");
}

/// Registers a service object of process `svc` with the manager and hands it
/// to process `cl`. Returns the handle `cl` got.
fn publish(w: &mut World, sm: ProcId, svc: (ProcId, i32), cl: (ProcId, i32)) -> u32 {
    publish_with(w, sm, svc, cl, FLAG_ACCEPTS_FDS | 0x7f)
}

/// `publish` with the object's flags.
fn publish_with(
    w: &mut World,
    sm: ProcId,
    svc: (ProcId, i32),
    cl: (ProcId, i32),
    flags: u32,
) -> u32 {
    let o = obj(TYPE_BINDER, flags, 0xAAAA, 0xBBBB);
    let t = w.txn(svc.1, BC_TRANSACTION, 0, 3, 0, &o, &[0]);
    let r = w.wr(svc.0, svc.1, &t);
    // The owner is told to take references on its object.
    let owner = r.iter().find(|x| x.0 == svc.0).unwrap();
    assert!(owner.3.contains(&Br::Ptr(BR_INCREFS, 0xAAAA, 0xBBBB)));
    assert!(owner.3.contains(&Br::Ptr(BR_ACQUIRE, 0xAAAA, 0xBBBB)));
    let mgr = r.iter().find(|x| x.0 == sm).unwrap();
    let Br::Txn { data, buffer, .. } = txn_of(&mgr.3) else {
        unreachable!()
    };
    assert_eq!(u32le(&data, 0), TYPE_HANDLE);
    let h = u64le(&data, 8) as u32;
    assert_eq!(h, 1);

    // The manager keeps the handle, frees the buffer and replies.
    let mut wb = cmd32(BC_ACQUIRE, h);
    wb.extend(cmd64(BC_FREE_BUFFER, buffer));
    wb.extend(w.txn(10, BC_REPLY, 0, 0, 0, &[], &[]));
    w.wr(sm, 10, &wb);
    assert!(w.wr(sm, 10, &[]).is_empty());
    let mut done = ptr_cookie(BC_INCREFS_DONE, 0xAAAA, 0xBBBB);
    done.extend(ptr_cookie(BC_ACQUIRE_DONE, 0xAAAA, 0xBBBB));
    let r = w.wr(svc.0, svc.1, &done);
    let Br::Txn { buffer, .. } = txn_of(&r.iter().find(|x| x.0 == svc.0).unwrap().3) else {
        unreachable!()
    };
    w.w(svc.0, svc.1, &cmd64(BC_FREE_BUFFER, buffer));

    // A client asks the manager, which answers with its handle.
    let t = w.txn(cl.1, BC_TRANSACTION, 0, 1, 0, b"name", &[]);
    let r = w.wr(cl.0, cl.1, &t);
    let Br::Txn { buffer, .. } = txn_of(&r.iter().find(|x| x.0 == sm).unwrap().3) else {
        unreachable!()
    };
    let mut wb = cmd64(BC_FREE_BUFFER, buffer);
    wb.extend(w.txn(
        10,
        BC_REPLY,
        0,
        0,
        0,
        &obj(TYPE_HANDLE, 0, h as u64, 0),
        &[0],
    ));
    w.wr(sm, 10, &wb);
    assert!(w.wr(sm, 10, &[]).is_empty());
    let r = w.wr(cl.0, cl.1, &[]);
    let Br::Txn { data, buffer, .. } = txn_of(&only(&r).3) else {
        unreachable!()
    };
    assert_eq!(u32le(&data, 0), TYPE_HANDLE);
    let ch = u64le(&data, 8) as u32;
    let mut wb = cmd32(BC_ACQUIRE, ch);
    wb.extend(cmd64(BC_FREE_BUFFER, buffer));
    w.w(cl.0, cl.1, &wb);
    ch
}

#[test]
fn objects_travel_as_handles_and_come_home_as_pointers() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let svc = w.proc(30);
    let cl = w.proc(40);
    let h = publish(&mut w, sm, (svc, 30), (cl, 40));
    assert_eq!(
        h, 1,
        "the first handle in a process that is not the manager"
    );

    // A service thread waits; the client calls the object.
    w.enter(svc, 31);
    let t = w.txn(40, BC_TRANSACTION, h, 99, 0, b"ping", &[]);
    let r = w.wr(cl, 40, &t);
    let got = r.iter().find(|x| x.0 == svc).unwrap();
    assert_eq!(got.1, 31);
    let Br::Txn {
        cmd,
        ptr,
        cookie,
        code,
        pid,
        ..
    } = txn_of(&got.3)
    else {
        unreachable!()
    };
    assert_eq!(
        (cmd, ptr, cookie, code, pid),
        (BR_TRANSACTION, 0xAAAA, 0xBBBB, 99, 40)
    );

    // Sending the handle back to its owner turns it into the pointer again.
    let mut w2 = World::new();
    let sm2 = with_manager(&mut w2);
    let svc2 = w2.proc(30);
    let cl2 = w2.proc(40);
    let h2 = publish(&mut w2, sm2, (svc2, 30), (cl2, 40));
    w2.enter(svc2, 31);
    let t = w2.txn(
        40,
        BC_TRANSACTION,
        h2,
        5,
        0,
        &obj(TYPE_HANDLE, 0, h2 as u64, 0),
        &[0],
    );
    let r = w2.wr(cl2, 40, &t);
    let Br::Txn { data, .. } = txn_of(&r.iter().find(|x| x.0 == svc2).unwrap().3) else {
        unreachable!()
    };
    assert_eq!(u32le(&data, 0), TYPE_BINDER);
    assert_eq!((u64le(&data, 8), u64le(&data, 16)), (0xAAAA, 0xBBBB));
}

#[test]
fn an_object_that_asks_gets_the_senders_security_context() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let svc = w.proc(30);
    let cl = w.proc(40);
    let h = publish_with(
        &mut w,
        sm,
        (svc, 30),
        (cl, 40),
        FLAG_TXN_SECURITY_CTX | 0x7f,
    );
    w.enter(svc, 31);
    let t = w.txn(40, BC_TRANSACTION, h, 7, 0, b"state", &[]);
    let r = w.wr(cl, 40, &t);
    let got = r.iter().find(|x| x.0 == svc).unwrap();
    let Br::Txn {
        cmd,
        code,
        data,
        secctx,
        buffer,
        ..
    } = txn_of(&got.3)
    else {
        unreachable!()
    };
    assert_eq!(
        (cmd, code, &data[..]),
        (BR_TRANSACTION_SEC_CTX, 7, &b"state"[..])
    );
    assert_eq!(secctx.as_deref(), Some(&b"u:r:nestbox:s0\0"[..]));
    // The reply goes back as usual.
    let mut wb = cmd64(BC_FREE_BUFFER, buffer);
    wb.extend(w.txn(30, BC_REPLY, 0, 0, 0, b"ok", &[]));
    let r = w.wr(svc, 31, &wb);
    let Br::Txn {
        cmd, data, secctx, ..
    } = txn_of(&r.iter().find(|x| x.0 == cl).unwrap().3)
    else {
        unreachable!()
    };
    assert_eq!((cmd, &data[..], secctx), (BR_REPLY, &b"ok"[..], None));

    // The manager's object did not ask: plain BR_TRANSACTION.
    let t = w.txn(40, BC_TRANSACTION, 0, 1, 0, b"name", &[]);
    let r = w.wr(cl, 40, &t);
    let Br::Txn { cmd, secctx, .. } = txn_of(&r.iter().find(|x| x.0 == sm).unwrap().3) else {
        unreachable!()
    };
    assert_eq!((cmd, secctx), (BR_TRANSACTION, None));
}

#[test]
fn death_is_reported_and_calls_to_the_dead_fail() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let svc = w.proc(30);
    let cl = w.proc(40);
    let h = publish(&mut w, sm, (svc, 30), (cl, 40));

    assert!(
        w.wr(cl, 40, &death(BC_REQUEST_DEATH_NOTIFICATION, h, 0xD1))
            .is_empty()
    );
    // A second client thread is in the middle of a call when the service dies.
    w.enter(svc, 31);
    let t = w.txn(40, BC_TRANSACTION, h, 1, 0, b"x", &[]);
    w.wr(cl, 41, &t);
    assert!(w.wr(cl, 41, &[]).is_empty());

    w.b.release(svc);
    let r = w.done();
    let t40 = r.iter().find(|x| x.1 == 40).unwrap();
    assert!(t40.3.contains(&Br::Death(BR_DEAD_BINDER, 0xD1)));
    let t41 = r.iter().find(|x| x.1 == 41).unwrap();
    assert!(t41.3.contains(&Br::Simple(BR_DEAD_REPLY)));

    // A new call to the dead object fails at once.
    let t = w.txn(40, BC_TRANSACTION, h, 1, 0, b"x", &[]);
    let r = w.wr(cl, 41, &t);
    assert!(only(&r).3.contains(&Br::Simple(BR_DEAD_REPLY)));

    // Acknowledge, drop every reference: nothing may be left.
    let mut wb = cmd64(BC_DEAD_BINDER_DONE, 0xD1);
    wb.extend(death(BC_CLEAR_DEATH_NOTIFICATION, h, 0xD1));
    wb.extend(cmd32(BC_RELEASE, h));
    let r = w.wr(cl, 40, &wb);
    assert!(
        only(&r)
            .3
            .contains(&Br::Death(BR_CLEAR_DEATH_NOTIFICATION_DONE, 0xD1))
    );
    w.b.release(cl);
    w.b.release(sm);
    assert_eq!(w.b.counts(), (0, 0, 0));
    assert!(w.b.deaths.is_empty());
}

#[test]
fn descriptors_are_handed_over() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let svc = w.proc(30);
    let cl = w.proc(40);
    let h = publish(&mut w, sm, (svc, 30), (cl, 40));
    w.enter(svc, 31);

    let mut data = vec![0u8; 8];
    data.extend(obj(TYPE_FD, 0, 5, 0));
    let t = w.txn(40, BC_TRANSACTION, h, 1, TF_ACCEPT_FDS, &data, &[8]);
    let r = w.wr(cl, 40, &t);
    let got = r.iter().find(|x| x.0 == svc).unwrap();
    let Br::Txn { buffer, .. } = txn_of(&got.3) else {
        unreachable!()
    };
    // Descriptor 5 of the sender, to be stored in the object's handle field.
    assert_eq!(got.4, vec![((buffer - BASE) as u32 + 8 + 8, 1005)]);

    // A descriptor the sender does not have fails the call.
    let t = w.txn(40, BC_TRANSACTION, h, 1, 0, &obj(TYPE_FD, 0, 500, 0), &[0]);
    let r = w.wr(cl, 41, &t);
    assert!(only(&r).3.contains(&Br::Simple(BR_FAILED_REPLY)));
}

#[test]
fn one_way_calls_to_one_object_are_serialised() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let svc = w.proc(30);
    let cl = w.proc(40);
    let h = publish(&mut w, sm, (svc, 30), (cl, 40));

    assert!(!w.b.poll_ready(svc));
    w.b.take_touched();
    for code in [1, 2] {
        let t = w.txn(40, BC_TRANSACTION, h, code, TF_ONE_WAY, b"x", &[]);
        w.wr(cl, 40, &t);
    }
    // Nobody is reading in the service: its descriptor polls readable.
    assert!(w.b.poll_ready(svc));
    assert!(w.b.take_touched().contains(&svc));
    // Two idle service threads, but only the first call is delivered.
    let r1 = w.wr(svc, 31, &BC_ENTER_LOOPER.to_le_bytes());
    let Br::Txn {
        code, buffer, pid, ..
    } = txn_of(&only(&r1).3)
    else {
        unreachable!()
    };
    assert_eq!((code, pid), (1, 0));
    w.enter(svc, 32);
    // Freeing the first buffer releases the second call to the same thread.
    let r = w.wr(svc, 31, &cmd64(BC_FREE_BUFFER, buffer));
    let Br::Txn { code, .. } = txn_of(&r.iter().find(|x| x.1 == 31).unwrap().3) else {
        unreachable!()
    };
    assert_eq!(code, 2);
}

#[test]
fn an_interrupted_read_is_cancelled_once() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    w.b.cancel(sm, 10);
    let r = w.done();
    assert_eq!(only(&r).2, -EINTR);
    w.b.cancel(sm, 10);
    assert!(w.done().is_empty());
}

#[test]
fn a_non_blocking_read_without_work_fails_at_once() {
    // The broker ends a non-blocking read that would wait (card B10); the
    // write part stays done and the thread can wait again afterwards.
    const EAGAIN: i32 = 11;
    let mut w = World::new();
    let _sm = with_manager(&mut w);
    let p = w.proc(2);
    w.enter(p, 20);
    w.b.cancel_with(p, 20, -EAGAIN);
    let r = w.done();
    assert_eq!((only(&r).0, only(&r).1, only(&r).2), (p, 20, -EAGAIN));
    w.b.cancel_with(p, 20, -EAGAIN);
    assert!(w.done().is_empty());
    assert!(w.wr(p, 20, &[]).is_empty());
}

#[test]
fn closing_the_descriptor_wakes_every_waiting_thread() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let p = w.proc(2);
    w.enter(p, 20);
    w.enter(p, 21);
    // A thread that is not waiting gets nothing.
    let r = w.wr(p, 22, &BC_ENTER_LOOPER.to_le_bytes());
    assert_eq!(only(&r).3, vec![Br::Simple(BR_NOOP)]);

    w.b.wake_threads(p);
    let mut r = w.done();
    r.sort_by_key(|d| d.1);
    assert_eq!(r.len(), 2);
    assert_eq!((r[0].0, r[0].1, r[0].2), (p, 20, -EINTR));
    assert_eq!((r[1].0, r[1].1, r[1].2), (p, 21, -EINTR));
    // The other process is untouched, and the woken threads can wait again.
    w.b.wake_threads(p);
    assert!(w.done().is_empty());
    assert!(w.wr(p, 20, &[]).is_empty());
    w.b.cancel(sm, 10);
    assert_eq!(only(&w.done()).2, -EINTR);
}

#[test]
fn bad_input_does_not_panic() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let c = w.proc(20);
    // Unknown handle, truncated command, wild pointers, absurd sizes.
    let t = w.txn(20, BC_TRANSACTION, 77, 1, 0, b"x", &[]);
    assert!(
        only(&w.wr(c, 20, &t))
            .3
            .contains(&Br::Simple(BR_FAILED_REPLY))
    );
    assert_eq!(only(&w.wr(c, 20, &BC_TRANSACTION.to_le_bytes())).2, -EFAULT);
    assert_eq!(only(&w.wr(c, 20, &0x63ffu32.to_le_bytes())).2, -EINVAL);
    let mut t = w.txn(20, BC_TRANSACTION, 0, 1, 0, b"x", &[]);
    t[4 + TR_DATA_PTR..4 + TR_DATA_PTR + 8].copy_from_slice(&u64::MAX.to_le_bytes()[..]);
    t[4 + TR_DATA_SIZE..4 + TR_DATA_SIZE + 8].copy_from_slice(&64u64.to_le_bytes());
    assert!(
        only(&w.wr(c, 20, &t))
            .3
            .contains(&Br::Simple(BR_FAILED_REPLY))
    );
    t[4 + TR_DATA_SIZE..4 + TR_DATA_SIZE + 8].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(
        only(&w.wr(c, 20, &t))
            .3
            .contains(&Br::Simple(BR_FAILED_REPLY))
    );
    // An object offset outside the data.
    let t = w.txn(
        20,
        BC_TRANSACTION,
        0,
        1,
        0,
        &obj(TYPE_BINDER, 0, 1, 1),
        &[8],
    );
    assert!(
        only(&w.wr(c, 20, &t))
            .3
            .contains(&Br::Simple(BR_FAILED_REPLY))
    );
    let mut junk = cmd32(BC_RELEASE, 9);
    junk.extend(cmd64(BC_FREE_BUFFER, 12345));
    junk.extend(cmd64(BC_DEAD_BINDER_DONE, 1));
    junk.extend(ptr_cookie(BC_ACQUIRE_DONE, 1, 2));
    w.b.write_read(&mut w.h, c, 20, 0, &junk, 0, 0, 0);
    assert_eq!(only(&w.done()).2, 0);
    w.b.thread_exit(c, 20);
    w.b.thread_exit(c, 999);
    w.b.release(c);
    w.b.release(c);
    w.b.release(sm);
    assert_eq!(w.b.counts(), (0, 0, 0));
}

/// `struct binder_buffer_object` (Linux 4.14).
fn ptr_obj(flags: u32, buffer: u64, length: u64, parent: u64, parent_offset: u64) -> Vec<u8> {
    let mut o = TYPE_PTR.to_le_bytes().to_vec();
    o.extend_from_slice(&flags.to_le_bytes());
    for v in [buffer, length, parent, parent_offset] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o
}

/// `struct binder_fd_array_object`.
fn fda_obj(num: u64, parent: u64, parent_offset: u64) -> Vec<u8> {
    let mut o = TYPE_FDA.to_le_bytes().to_vec();
    o.extend_from_slice(&0u32.to_le_bytes());
    for v in [num, parent, parent_offset] {
        o.extend_from_slice(&v.to_le_bytes());
    }
    o
}

/// The shape of a HIDL call (libhwbinder): a root buffer holding a pointer
/// to a child buffer and an array of descriptors.
fn hidl_call(w: &mut World, pid: i32, h: u32, extra: u64, objs: &[Vec<u8>]) -> Vec<u8> {
    let data: Vec<u8> = objs.concat();
    let mut offs = Vec::new();
    let mut at = 0u64;
    for o in objs {
        offs.push(at);
        at += o.len() as u64;
    }
    let mut t = w.txn(pid, BC_TRANSACTION_SG, h, 1, TF_ACCEPT_FDS, &data, &offs);
    t.extend_from_slice(&extra.to_le_bytes());
    t
}

#[test]
fn scatter_gather_buffers_and_descriptor_arrays() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let svc = w.proc(30);
    let cl = w.proc(40);
    let h = publish(&mut w, sm, (svc, 30), (cl, 40));
    w.enter(svc, 31);

    // In the caller's memory: the child, then the root, whose field at 8
    // points to the child and whose field at 16 holds descriptors 5 and 6.
    let child = w.put(40, b"child-data");
    let mut root = vec![0xEEu8; 8];
    root.extend_from_slice(&child.to_le_bytes());
    root.extend_from_slice(&5u32.to_le_bytes());
    root.extend_from_slice(&6u32.to_le_bytes());
    root.extend_from_slice(&[0; 8]);
    let root_at = w.put(40, &root);
    let objs = [
        ptr_obj(0, root_at, 32, 0, 0),
        ptr_obj(PTR_HAS_PARENT, child, 10, 0, 8),
        fda_obj(2, 0, 16),
    ];
    let t = hidl_call(&mut w, 40, h, 32 + 16, &objs);
    let r = w.wr(cl, 40, &t);
    let got = r.iter().find(|x| x.0 == svc).expect("delivered");
    let Br::Txn { data, buffer, .. } = txn_of(&got.3) else {
        unreachable!()
    };
    // The buffers follow the data and the offsets, in the receiver.
    let root_new = u64le(&data, 8);
    let child_new = u64le(&data, 40 + 8);
    let sg = buffer + 112 + 24;
    assert_eq!((root_new, child_new), (sg, sg + 32));
    let mem = &w.h.bufs[&svc];
    let at = |a: u64| (a - BASE) as usize;
    assert_eq!(&mem[at(child_new)..at(child_new) + 10], b"child-data");
    // The root's pointer now points to the receiver's copy of the child.
    assert_eq!(u64le(mem, at(root_new) + 8), child_new);
    assert_eq!(&mem[at(root_new)..at(root_new) + 8], &[0xEE; 8]);
    // Descriptors 5 and 6, stored over the sender's numbers in the root,
    // to be closed by the receiver's shim when it frees the buffer.
    let pos = at(root_new) as u32 + 16;
    assert_eq!(
        got.4,
        vec![
            (pos | FIX_CLOSE_ON_FREE, 1005),
            ((pos + 4) | FIX_CLOSE_ON_FREE, 1006)
        ]
    );

    // A reply with BC_REPLY_SG and no objects.
    let mut reply = w.txn(30, BC_REPLY_SG, 0, 0, 0, b"done", &[]);
    reply.extend_from_slice(&0u64.to_le_bytes());
    let mut wr = cmd64(BC_FREE_BUFFER, buffer);
    wr.extend(reply);
    let r = w.wr(svc, 31, &wr);
    let caller = r.iter().find(|x| x.0 == cl).unwrap();
    let Br::Txn { cmd, data, .. } = txn_of(&caller.3) else {
        unreachable!()
    };
    assert_eq!((cmd, data.as_slice()), (BR_REPLY, &b"done"[..]));
}

#[test]
fn bad_scatter_gather_fails_the_call() {
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let svc = w.proc(30);
    let cl = w.proc(40);
    let h = publish(&mut w, sm, (svc, 30), (cl, 40));
    let root = w.put(40, &[0u8; 32]);
    let cases: Vec<(u64, Vec<Vec<u8>>)> = vec![
        // Not enough room for the buffer.
        (16, vec![ptr_obj(0, root, 32, 0, 0)]),
        // A size that is not a multiple of 8.
        (36, vec![ptr_obj(0, root, 32, 0, 0)]),
        // The parent is the object itself, or later.
        (64, vec![ptr_obj(PTR_HAS_PARENT, root, 32, 0, 0)]),
        // The fixup lies outside the parent.
        (
            64,
            vec![
                ptr_obj(0, root, 32, 0, 0),
                ptr_obj(PTR_HAS_PARENT, root, 8, 0, 28),
            ],
        ),
        // A descriptor array whose parent is not a buffer.
        (0, vec![obj(TYPE_FD, 0, 5, 0), fda_obj(1, 0, 0)]),
        // Descriptors past the end of the parent.
        (32, vec![ptr_obj(0, root, 32, 0, 0), fda_obj(3, 0, 24)]),
        // A descriptor the sender does not have.
        (32, vec![ptr_obj(0, root, 32, 0, 0), fda_obj(1, 0, 0)]),
    ];
    // The last case: descriptor 500 in the root.
    let bad_fd = w.put(40, &[500u32.to_le_bytes(), [0; 4]].concat());
    for (i, (extra, objs)) in cases.into_iter().enumerate() {
        let mut objs = objs;
        if i == 6 {
            objs[0] = ptr_obj(0, bad_fd, 8, 0, 0);
            objs[1] = fda_obj(1, 0, 0);
        }
        let t = hidl_call(&mut w, 40, h, extra, &objs);
        let r = w.wr(cl, 41, &t);
        assert!(
            only(&r).3.contains(&Br::Simple(BR_FAILED_REPLY)),
            "case {i}: {:?}",
            r
        );
    }
    assert_eq!(w.b.counts().2, 0, "no transaction left behind");
}

#[test]
fn a_dead_reply_comes_after_the_deferred_complete() {
    // A synchronous call whose target dies: the caller learns that its call
    // was sent before it learns the target is gone, in one read, as from
    // Linux 4.14. A BR_TRANSACTION_COMPLETE left for later would reach a
    // thread back in its loop (libhwbinder aborts on it).
    let mut w = World::new();
    let sm = with_manager(&mut w);
    let c = w.proc(20);
    // A thread's first ioctl never blocks (NEED_RETURN).
    assert_eq!(only(&w.wr(c, 21, &[])).3, vec![Br::Simple(BR_NOOP)]);
    let t = w.txn(20, BC_TRANSACTION, 0, 7, 0, b"hi", &[]);
    let r = w.wr(c, 21, &t);
    assert!(r.iter().all(|x| x.0 != c), "the caller waits for the reply");
    w.b.release(sm);
    let r = w.done();
    let caller = r.iter().find(|x| x.0 == c).expect("the caller is answered");
    let cmds: Vec<&Br> = caller
        .3
        .iter()
        .filter(|b| **b != Br::Simple(BR_NOOP))
        .collect();
    assert_eq!(
        cmds,
        vec![
            &Br::Simple(BR_TRANSACTION_COMPLETE),
            &Br::Simple(BR_DEAD_REPLY)
        ]
    );
    assert!(w.wr(c, 21, &[]).is_empty(), "nothing left over");
}

/// Protocol 7 (card E4): a narrow `binder_transaction_data`.
fn txn7(
    cmd: u32,
    handle: u32,
    code: u32,
    flags: u32,
    size: (usize, usize),
    ptrs: (u64, u64),
) -> Vec<u8> {
    let mut w = cmd.to_le_bytes().to_vec();
    for v in [
        handle,
        0,
        code,
        flags,
        0,
        0,
        size.0 as u32,
        size.1 as u32,
        ptrs.0 as u32,
        ptrs.1 as u32,
    ] {
        w.extend_from_slice(&v.to_le_bytes());
    }
    w
}

/// The narrow read commands in `d`: code and argument.
fn cmds7(d: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= d.len() {
        let cmd = u32le(d, i);
        let sz = ((cmd >> 16) & 0x3fff) as usize;
        out.push((cmd, d[i + 4..i + 4 + sz].to_vec()));
        i += 4 + sz;
    }
    out
}

#[test]
fn protocol_7_carries_32_bit_structures() {
    const BC_TRANSACTION7: u32 = 0x4028_6300;
    const BC_REPLY7: u32 = 0x4028_6301;
    const BC_FREE_BUFFER7: u32 = 0x4004_6303;
    const BR_TRANSACTION7: u32 = 0x8028_7202;
    const BR_REPLY7: u32 = 0x8028_7203;
    const BR_INCREFS7: u32 = 0x8008_7207;
    let mut w = World::new();
    w.b.narrow = true;
    let sm = with_manager(&mut w);
    let cl = w.proc(20);

    // The client hands the manager a local object: 4 bytes, then a
    // 16-byte flat_binder_object, its offset a u32.
    let mut data = 7u32.to_le_bytes().to_vec();
    for v in [TYPE_BINDER, 0, 0x1234, 0x5678] {
        data.extend_from_slice(&v.to_le_bytes());
    }
    let d = w.put(20, &data);
    let o = w.put(20, &4u32.to_le_bytes());
    let call = txn7(BC_TRANSACTION7, 0, 3, 0, (data.len(), 4), (d, o));
    w.b.write_read(&mut w.h, cl, 20, 1020, &call, 0, 256, 0);
    let done = w.b.take_completions();
    // A thread's first ioctl returns at once (NEED_RETURN): the whole
    // narrow command was consumed.
    let first = done
        .iter()
        .find(|c| c.proc == cl)
        .expect("the client's first call returns");
    assert_eq!(first.write_consumed, call.len() as u64);
    let mut client_read = cmds7(&first.data);
    let to_sm = done
        .iter()
        .find(|c| c.proc == sm)
        .expect("the manager wakes up");
    let (_, tr) = cmds7(&to_sm.data)
        .into_iter()
        .find(|(c, _)| *c == BR_TRANSACTION7)
        .expect("a protocol 7 transaction");
    assert_eq!(tr.len(), 40);
    let f = |i: usize| u32le(&tr, i);
    assert_eq!(
        (f(8), f(16), f(24), f(28)),
        (3, 20, 20, 4),
        "code, pid, sizes"
    );
    let (buf, offs) = (
        (f(32) as u64 - BASE) as usize,
        (f(36) as u64 - BASE) as usize,
    );
    let mem = &w.h.bufs[&sm];
    assert_eq!(u32le(mem, offs), 4);
    assert_eq!(
        u32le(mem, buf + 4),
        TYPE_HANDLE,
        "the object became a handle"
    );
    assert_ne!(u32le(mem, buf + 12), 0);
    assert_eq!(u32le(mem, buf + 16), 0, "no cookie for a handle");

    // The manager frees the buffer and replies; the client learns of its
    // object's new reference in protocol 7 too.
    let mut reply = cmd32(BC_FREE_BUFFER7, f(32));
    reply.extend(txn7(BC_REPLY7, 0, 0, 0, (0, 0), (0, 0)));
    w.b.write_read(&mut w.h, sm, 10, 1010, &reply, 0, 256, 0);
    let mut done = w.b.take_completions();
    w.b.write_read(&mut w.h, cl, 20, 1020, &[], 0, 256, 0);
    done.extend(w.b.take_completions());
    let to_cl = done
        .iter()
        .find(|c| c.proc == cl)
        .expect("the client gets its reply");
    assert_eq!(to_cl.status, 0);
    client_read.extend(cmds7(&to_cl.data));
    let cmds = client_read;
    assert!(cmds.iter().any(|(c, _)| *c == BR_REPLY7), "{cmds:x?}");
    let incref = cmds
        .iter()
        .find(|(c, _)| *c == BR_INCREFS7)
        .expect("BR_INCREFS");
    assert_eq!((u32le(&incref.1, 0), u32le(&incref.1, 4)), (0x1234, 0x5678));
    let to_sm = done
        .iter()
        .find(|c| c.proc == sm)
        .expect("the manager's write completes");
    assert_eq!(to_sm.write_consumed, reply.len() as u64);
}

#[test]
fn protocol_7_widening_maps_consumed_bytes_back() {
    let w = [
        cmd32(0x4004_6304, 1),            // BC_INCREFS
        0x630cu32.to_le_bytes().to_vec(), // BC_ENTER_LOOPER
        cmd32(0x4004_6310, 0xabcd),       // BC_DEAD_BINDER_DONE
    ]
    .concat();
    let (wide, marks) = narrow::widen(&w);
    assert_eq!(wide.len(), 8 + 4 + 12);
    assert_eq!(u32le(&wide, 12), 0x4008_6310);
    assert_eq!(u64le(&wide, 16), 0xabcd);
    assert_eq!(narrow::consumed(&marks, 12), 12);
    assert_eq!(narrow::consumed(&marks, wide.len()), w.len());
    // An unknown command is left for the driver to refuse.
    let (wide, marks) = narrow::widen(&[cmd32(0x4004_6304, 1), cmd32(0x4004_63ff, 0)].concat());
    assert_eq!(wide.len(), 16);
    assert_eq!(narrow::consumed(&marks, 8), 8);
}

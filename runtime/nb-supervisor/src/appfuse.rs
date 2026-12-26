//! The guest's `/dev/fuse` (syscalls.md section 16.3). An app cannot open
//! the phone's, nor mount anything, so the supervisor plays the kernel.
//!
//! Each open is one end of a socket pair whose other end a thread here
//! serves. It starts with the kernel's first request, `FUSE_INIT`. For the
//! emulated storage of Android 11 and later that is all: the guest reaches
//! `/data/media` without it, and MediaProvider's daemon only has to see it.
//!
//! The other user is AppFuse, behind `StorageManager.openProxyFileDescriptor`
//! (Android 8): files whose content an app makes up as it is read. vold
//! mounts one per app at `/mnt/appfuse/<uid>_<mount>` and opens the files
//! there by number; the requests go through system_server to the app. The
//! shim tells the session its mount's name (`MOUNTED`), and sends vold's
//! opens here (`open`). There is no kernel to turn later reads of the
//! descriptor into requests, so the guest gets a plain file, which is filled
//! from the app at once, in the background:
//!
//! - until it is full, its mode has the sticky bit and this side holds a
//!   lock (`flock`) on it. The shim of the process that receives it over
//!   binder waits for that lock before the program sees the descriptor.
//!   vold and system_server do not wait: they hold locks meanwhile.
//! - when its last descriptor is closed (inotify), what the guest changed
//!   goes back to the app (`FUSE_WRITE`), then `FUSE_RELEASE`.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::hash::Hasher;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

const LOOKUP: u32 = 1;
const OPEN: u32 = 14;
const READ: u32 = 15;
const WRITE: u32 = 16;
const RELEASE: u32 = 18;
const FSYNC: u32 = 20;
const INIT: u32 = 26;

const IN_HEADER: usize = 40;
const OUT_HEADER: usize = 16;

/// Bytes asked for at once; AppFuse allows up to 128 KiB.
const READ_CHUNK: u64 = 64 << 10;
/// Changes are found and written back in blocks of this size.
const BLOCK: usize = 16 << 10;
/// Free space to leave on the phone.
const KEEP_FREE: u64 = 256 << 20;

/// What the shim sends on the guest's end when it is mounted, then the
/// mount's name. No reply starts like this: it would be 1.3 GB long.
const MOUNTED: &[u8] = b"NBMOUNT:";

/// Mode of a file that is not filled yet.
const PENDING: u32 = 0o1600;

struct OpenReq {
    /// The shim waits on it for the answer.
    conn: OwnedFd,
    file: String,
    flags: i32,
}

struct Mount {
    opens: Sender<OpenReq>,
    /// An eventfd that wakes the session's thread.
    wake: Arc<File>,
}

type Mounts = Arc<Mutex<HashMap<String, Mount>>>;

pub struct AppFuse {
    /// Where the files are made (and unlinked at once).
    dir: PathBuf,
    mounts: Mounts,
}

fn put(v: &mut Vec<u8>, words: &[u64]) {
    for w in words {
        v.extend(w.to_le_bytes());
    }
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    b.get(i..i + 8)
        .map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()))
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    b.get(i..i + 4)
        .map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()))
}

/// A request: `struct fuse_in_header`, then `body`.
fn request(op: u32, unique: u64, node: u64, body: &[u8]) -> Vec<u8> {
    let len = IN_HEADER + body.len();
    let mut r = Vec::with_capacity(len);
    r.extend((len as u32).to_le_bytes());
    r.extend(op.to_le_bytes());
    put(&mut r, &[unique, node, 0, 0]); // then uid, gid, pid, padding
    r.extend(body);
    r
}

/// `struct fuse_init_in`: protocol 7.12, not the 7.31 Linux sends. From
/// 7.14 on libfuse reads the device with splice() into a non-blocking pipe,
/// which on newer phone kernels does not wait for a socket (`EAGAIN`):
/// libfuse then ended the session.
fn init_request() -> Vec<u8> {
    let mut b = Vec::new();
    for v in [7u32, 12, 128 << 10, 0] {
        b.extend(v.to_le_bytes()); // major, minor, read-ahead, flags
    }
    request(INIT, 2, 0, &b)
}

/// `struct fuse_read_in` and `fuse_write_in`.
fn transfer(fh: u64, offset: u64, size: u32) -> Vec<u8> {
    let mut b = Vec::new();
    put(&mut b, &[fh, offset, size as u64, 0, 0]); // flags, lock owner
    b
}

/// The answer to the shim's `open`: the errno (0: none) with the descriptor.
fn answer(conn: &OwnedFd, errno: i32, fd: Option<RawFd>) {
    let sock = conn.as_raw_fd();
    let ok = crate::gfpipe::send_with_fd(sock, &errno.to_le_bytes(), fd);
    if !ok {
        eprintln!("nb-run: appfuse: no answer sent");
    }
}

fn hash(b: &[u8]) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    h.write(b);
    h.finish()
}

/// `read_at` until `buf` is full or the file ends.
fn read_block(f: &File, buf: &mut [u8], off: u64) -> usize {
    let mut n = 0;
    while n < buf.len() {
        match f.read_at(&mut buf[n..], off + n as u64) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    n
}

fn free_space(dir: &Path) -> u64 {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return 0;
    };
    // SAFETY: a valid path and output buffer.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut s) != 0 {
            return 0;
        }
        s.f_bavail as u64 * s.f_frsize as u64
    }
}

impl AppFuse {
    pub fn new(dir: PathBuf) -> AppFuse {
        AppFuse {
            dir,
            mounts: Mounts::default(),
        }
    }

    /// The shim opened `/dev/fuse`: gives it its end over `conn`.
    pub fn open_device(&self, conn: OwnedFd) {
        let mut sv = [-1; 2];
        let kind = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC;
        // SAFETY: valid output array.
        if unsafe { libc::socketpair(libc::AF_UNIX, kind, 0, sv.as_mut_ptr()) } != 0 {
            return answer(&conn, libc::EMFILE, None);
        }
        // SAFETY: two new descriptors.
        let (ours, theirs) = unsafe { (OwnedFd::from_raw_fd(sv[0]), OwnedFd::from_raw_fd(sv[1])) };
        let size = 1 << 20;
        for fd in [&ours, &theirs] {
            // SAFETY: a valid option value. A whole reply must fit.
            unsafe {
                libc::setsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_SNDBUF,
                    (&raw const size).cast(),
                    4,
                )
            };
        }
        let s = Session::new(ours, self.dir.clone(), self.mounts.clone());
        s.send(&init_request());
        answer(&conn, 0, Some(theirs.as_raw_fd()));
        std::thread::spawn(move || s.run());
    }

    /// vold opens `/mnt/appfuse/<spec>`: `<mount>/<file>:<flags>`.
    pub fn open_file(&self, conn: OwnedFd, spec: &str) {
        let parsed = spec.split_once('/').and_then(|(mount, rest)| {
            let (file, flags) = rest.split_once(':')?;
            Some((mount, file.to_string(), flags.parse().ok()?))
        });
        let Some((mount, file, flags)) = parsed else {
            return answer(&conn, libc::ENOENT, None);
        };
        let mounts = self.mounts.lock().unwrap();
        let Some(m) = mounts.get(mount) else {
            return answer(&conn, libc::ENOENT, None);
        };
        // A session that ended meanwhile drops the request, and the shim
        // sees the connection close.
        let _ = m.opens.send(OpenReq { conn, file, flags });
        wake(&m.wake);
    }
}

fn wake(fd: &File) {
    let one = 1u64;
    // SAFETY: an eventfd and eight valid bytes.
    unsafe { libc::write(fd.as_raw_fd(), (&raw const one).cast(), 8) };
}

/// One file a guest process has open.
struct Proxy {
    node: u64,
    fh: u64,
    size: u64,
    file: File,
    watch: i32,
    /// Open descriptions of the guest's.
    opens: i32,
    writable: bool,
    /// Filled up to here.
    next: u64,
    filled: bool,
    /// Of each block, once filled, if it is writable.
    hashes: Vec<u64>,
    /// Closed by the guest: the next block to look at for changes.
    closing: Option<u64>,
}

enum What {
    Lookup(OpenReq),
    Open(OpenReq, u64, u64),
    Read(u64),
    Write(u64),
    /// The answer does not matter.
    Last,
}

struct Session {
    sock: OwnedFd,
    dir: PathBuf,
    mounts: Mounts,
    name: Option<String>,
    opens: Receiver<OpenReq>,
    sender: Sender<OpenReq>,
    wake: Arc<File>,
    inotify: OwnedFd,
    unique: u64,
    waiting: HashMap<u64, What>,
    files: HashMap<u64, Proxy>,
    next_file: u64,
}

impl Session {
    fn new(sock: OwnedFd, dir: PathBuf, mounts: Mounts) -> Session {
        // SAFETY: two new descriptors.
        let (wake, inotify) = unsafe {
            (
                File::from_raw_fd(libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK)),
                OwnedFd::from_raw_fd(libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK)),
            )
        };
        let (sender, opens) = channel();
        Session {
            sock,
            dir,
            mounts,
            name: None,
            opens,
            sender,
            wake: Arc::new(wake),
            inotify,
            unique: 2,
            waiting: HashMap::new(),
            files: HashMap::new(),
            next_file: 0,
        }
    }

    fn send(&self, r: &[u8]) {
        // SAFETY: our own socket, a valid buffer.
        unsafe {
            libc::send(
                self.sock.as_raw_fd(),
                r.as_ptr().cast(),
                r.len(),
                libc::MSG_NOSIGNAL,
            )
        };
    }

    fn ask(&mut self, op: u32, node: u64, body: &[u8], what: What) {
        self.unique += 2;
        self.waiting.insert(self.unique, what);
        self.send(&request(op, self.unique, node, body));
    }

    fn run(mut self) {
        let mut buf = vec![0u8; 256 << 10];
        loop {
            let mut p = [
                self.sock.as_raw_fd(),
                self.wake.as_raw_fd(),
                self.inotify.as_raw_fd(),
            ]
            .map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            // SAFETY: a valid array.
            if unsafe { libc::poll(p.as_mut_ptr(), 3, -1) } < 0 {
                continue;
            }
            if p[2].revents != 0 {
                self.on_inotify(&mut buf);
            }
            if p[1].revents != 0 {
                // SAFETY: eight bytes of a valid buffer.
                unsafe { libc::read(self.wake.as_raw_fd(), buf.as_mut_ptr().cast(), 8) };
                while let Ok(req) = self.opens.try_recv() {
                    let mut name = req.file.clone().into_bytes();
                    name.push(0);
                    self.ask(LOOKUP, 1, &name, What::Lookup(req));
                }
            }
            if p[0].revents != 0 {
                // SAFETY: a valid buffer.
                let n = unsafe {
                    libc::recv(self.sock.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0)
                };
                if n <= 0 {
                    break;
                }
                let m = &buf[..n as usize];
                if let Some(name) = m.strip_prefix(MOUNTED) {
                    self.mounted(&String::from_utf8_lossy(name));
                } else if m.len() >= OUT_HEADER {
                    self.on_reply(m);
                }
            }
        }
        if let Some(name) = &self.name {
            let mut mounts = self.mounts.lock().unwrap();
            // A later mount may have the name by now.
            if mounts
                .get(name)
                .is_some_and(|m| Arc::ptr_eq(&m.wake, &self.wake))
            {
                mounts.remove(name);
            }
        }
        // The app is gone: whoever still waits gets what there is.
        for f in self.files.values_mut().filter(|f| !f.filled) {
            let _ = f.file.set_len(f.next);
            f.fill_done();
        }
    }

    fn mounted(&mut self, name: &str) {
        let m = Mount {
            opens: self.sender.clone(),
            wake: self.wake.clone(),
        };
        self.mounts.lock().unwrap().insert(name.to_string(), m);
        self.name = Some(name.to_string());
    }

    fn on_reply(&mut self, m: &[u8]) {
        let error = -(u32_at(m, 4) as i32);
        let Some(what) = self.waiting.remove(&u64_at(m, 8)) else {
            return; // FUSE_INIT's
        };
        let body = &m[OUT_HEADER..];
        match what {
            What::Lookup(req) if error != 0 => answer(&req.conn, error, None),
            What::Open(req, ..) if error != 0 => answer(&req.conn, error, None),
            What::Lookup(req) => {
                // fuse_entry_out: the node, then at 40 its attributes, whose
                // second field is the size.
                let (node, size) = (u64_at(body, 0), u64_at(body, 48));
                let flags = (req.flags & libc::O_ACCMODE) as u64;
                self.ask(
                    OPEN,
                    node,
                    &flags.to_le_bytes(),
                    What::Open(req, node, size),
                );
            }
            What::Open(req, node, size) => match self.make(&req, node, u64_at(body, 0), size) {
                Ok((id, guest)) => {
                    answer(&req.conn, 0, Some(guest.as_raw_fd()));
                    drop(guest);
                    self.fill(id);
                }
                Err(errno) => {
                    answer(&req.conn, errno, None);
                    self.release(node, u64_at(body, 0));
                }
            },
            What::Read(id) => {
                let Some(f) = self.files.get_mut(&id) else {
                    return;
                };
                let data = if error == 0 { body } else { &[] };
                let data = &data[..data.len().min((f.size - f.next) as usize)];
                if data.is_empty() || f.file.write_all_at(data, f.next).is_err() {
                    // The app failed to give the rest: the file ends here.
                    let _ = f.file.set_len(f.next);
                    f.size = f.next;
                }
                f.next += data.len() as u64;
                self.fill(id);
            }
            What::Write(id) => self.write_back(id),
            What::Last => {}
        }
    }

    /// The file for an open, and the guest's descriptor of it.
    fn make(&mut self, req: &OpenReq, node: u64, fh: u64, size: u64) -> Result<(u64, File), i32> {
        if size.saturating_add(KEEP_FREE) > free_space(&self.dir) {
            return Err(libc::ENOSPC);
        }
        let id = self.next_file;
        self.next_file += 1;
        let path = self
            .dir
            .join(format!("fuse-{:p}-{id}", Arc::as_ptr(&self.wake)));
        let r = (|| {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?;
            let (write, trunc) = (req.flags & libc::O_ACCMODE, req.flags & libc::O_TRUNC != 0);
            let size = if trunc { 0 } else { size };
            file.set_len(size)?;
            file.set_permissions(std::fs::Permissions::from_mode(PENDING))?;
            // SAFETY: our own descriptor; nobody else has the file yet.
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
            // From here on every open and close is a guest's.
            let c = std::ffi::CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
            let mask = libc::IN_OPEN | libc::IN_CLOSE;
            // SAFETY: a valid path.
            let watch =
                unsafe { libc::inotify_add_watch(self.inotify.as_raw_fd(), c.as_ptr(), mask) };
            if watch < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let guest = OpenOptions::new()
                .read(write != libc::O_WRONLY)
                .write(write != libc::O_RDONLY)
                .open(&path)?;
            let f = Proxy {
                node,
                fh,
                size,
                file,
                watch,
                opens: 0,
                writable: write != libc::O_RDONLY,
                next: 0,
                filled: false,
                hashes: Vec::new(),
                closing: None,
            };
            Ok((f, guest))
        })();
        let _ = std::fs::remove_file(&path);
        let (f, guest) = r.map_err(|e: std::io::Error| e.raw_os_error().unwrap_or(libc::EIO))?;
        self.files.insert(id, f);
        Ok((id, guest))
    }

    /// Asks for the next part of the file, or ends the filling.
    fn fill(&mut self, id: u64) {
        let Some(f) = self.files.get_mut(&id) else {
            return;
        };
        if f.closing.is_some() {
            // Closed before it was full: nothing can have changed.
            return self.finish(id);
        }
        if f.next < f.size {
            let n = READ_CHUNK.min(f.size - f.next) as u32;
            let (node, body) = (f.node, transfer(f.fh, f.next, n));
            self.ask(READ, node, &body, What::Read(id));
        } else {
            f.fill_done();
        }
    }

    fn on_inotify(&mut self, buf: &mut [u8]) {
        // SAFETY: a valid buffer.
        let n = unsafe { libc::read(self.inotify.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        let (mut at, mut touched) = (0, Vec::new());
        while at + 16 <= n.max(0) as usize {
            let (wd, mask) = (u32_at(buf, at) as i32, u32_at(buf, at + 4));
            at += 16 + u32_at(buf, at + 12) as usize;
            if let Some((&id, f)) = self.files.iter_mut().find(|(_, f)| f.watch == wd) {
                f.opens += (mask & libc::IN_OPEN != 0) as i32;
                f.opens -= (mask & libc::IN_CLOSE != 0) as i32;
                if mask & libc::IN_CLOSE != 0 {
                    touched.push(id);
                }
            }
        }
        for id in touched {
            let Some(f) = self.files.get_mut(&id) else {
                continue;
            };
            if f.opens <= 0 && f.closing.is_none() {
                f.closing = Some(0);
                // While it is being filled, the next answer ends it.
                if f.filled {
                    self.write_back(id);
                }
            }
        }
    }

    /// Sends the next changed block to the app, or ends the file.
    fn write_back(&mut self, id: u64) {
        let Some(f) = self.files.get_mut(&id) else {
            return;
        };
        let mut block = f.closing.unwrap_or(0);
        let mut buf = [0u8; BLOCK];
        while f.writable {
            let off = block * BLOCK as u64;
            let n = read_block(&f.file, &mut buf, off);
            if n == 0 {
                break;
            }
            let changed = f.hashes.get(block as usize) != Some(&hash(&buf[..n]));
            block += 1;
            if changed {
                f.closing = Some(block);
                let mut body = transfer(f.fh, off, n as u32);
                body.extend(&buf[..n]);
                let node = f.node;
                return self.ask(WRITE, node, &body, What::Write(id));
            }
        }
        self.finish(id);
    }

    fn finish(&mut self, id: u64) {
        if let Some(f) = self.files.remove(&id) {
            // SAFETY: our own descriptor.
            unsafe { libc::inotify_rm_watch(self.inotify.as_raw_fd(), f.watch as u32) };
            if f.writable {
                let mut body = Vec::new();
                put(&mut body, &[f.fh, 0]);
                self.ask(FSYNC, f.node, &body, What::Last);
            }
            self.release(f.node, f.fh);
        }
    }

    fn release(&mut self, node: u64, fh: u64) {
        let mut body = Vec::new();
        put(&mut body, &[fh, 0, 0]);
        self.ask(RELEASE, node, &body, What::Last);
    }
}

impl Proxy {
    /// Lets the guest's processes have it.
    fn fill_done(&mut self) {
        if self.writable {
            let mut buf = [0u8; BLOCK];
            loop {
                let n = read_block(&self.file, &mut buf, (self.hashes.len() * BLOCK) as u64);
                if n == 0 {
                    break;
                }
                self.hashes.push(hash(&buf[..n]));
            }
        }
        self.filled = true;
        let _ = self
            .file
            .set_permissions(std::fs::Permissions::from_mode(0o600));
        // SAFETY: our own descriptor.
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_whole() {
        let r = init_request();
        assert_eq!((r.len(), u32_at(&r, 0), u32_at(&r, 4)), (56, 56, INIT));
        assert_eq!((u32_at(&r, 40), u32_at(&r, 44), u32_at(&r, 52)), (7, 12, 0));
        let r = request(READ, 8, 3, &transfer(5, 4096, 100));
        assert_eq!((r.len(), u32_at(&r, 0)), (80, 80));
        assert_eq!((u64_at(&r, 8), u64_at(&r, 16)), (8, 3));
        assert_eq!(
            (u64_at(&r, 40), u64_at(&r, 48), u32_at(&r, 56)),
            (5, 4096, 100)
        );
    }
}

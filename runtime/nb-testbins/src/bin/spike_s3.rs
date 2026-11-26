//! Spike S3: what does the filesystem under the app's data directory support?

#[cfg(not(target_os = "android"))]
fn main() {}

#[cfg(target_os = "android")]
fn main() {
    android::main()
}

#[cfg(target_os = "android")]
mod android {
    use nb_testbins::{check, describe, fact, finish};
    use std::ffi::CString;
    use std::os::unix::fs::MetadataExt;

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    fn io<T>(r: std::io::Result<T>) -> String {
        match r {
            Ok(_) => "ok".into(),
            Err(e) => format!("FAIL {e}"),
        }
    }

    pub fn main() {
        let data = std::env::var("NB_DATA_DIR").unwrap_or_else(|_| ".".into());
        let d = format!("{data}/s3");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = |n: &str| format!("{d}/{n}");
        std::fs::write(p("file"), b"hello").unwrap();

        // SAFETY: libc calls with valid C strings and buffers; results checked.
        unsafe {
            let mut sfs: libc::statfs = std::mem::zeroed();
            libc::statfs(c(&d).as_ptr(), &mut sfs);
            fact("statfs_type", &format!("{:#x}", sfs.f_type));
            fact("name_max", &format!("{}", sfs.f_namelen));

            fact(
                "symlink_relative",
                &io(std::os::unix::fs::symlink("file", p("sym_rel"))),
            );
            fact(
                "symlink_absolute_dangling",
                &io(std::os::unix::fs::symlink("/system/bin/sh", p("sym_abs"))),
            );
            fact(
                "symlink_target_4000_bytes",
                &io(std::os::unix::fs::symlink("a/".repeat(2000), p("sym_long"))),
            );
            fact("hardlink", &io(std::fs::hard_link(p("file"), p("hard"))));
            fact(
                "hardlink_nlink",
                &format!(
                    "{}",
                    std::fs::metadata(p("file")).map(|m| m.nlink()).unwrap_or(0)
                ),
            );
            fact(
                "mkfifo",
                &describe(libc::mkfifo(c(&p("fifo")).as_ptr(), 0o600) as i64),
            );
            fact(
                "mknod_chr_1_3",
                &describe(libc::mknod(
                    c(&p("chr")).as_ptr(),
                    libc::S_IFCHR | 0o600,
                    libc::makedev(1, 3),
                ) as i64),
            );
            fact(
                "mknod_regular",
                &describe(libc::mknod(c(&p("reg")).as_ptr(), libc::S_IFREG | 0o600, 0) as i64),
            );

            let v = b"0:0:0755";
            let r = libc::setxattr(
                c(&p("file")).as_ptr(),
                c"user.nb".as_ptr(),
                v.as_ptr().cast(),
                v.len(),
                0,
            );
            fact("setxattr_user", &describe(r as i64));
            let mut buf = [0u8; 32];
            let r = libc::getxattr(
                c(&p("file")).as_ptr(),
                c"user.nb".as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
            );
            fact("getxattr_user", &describe(r as i64));
            let r = libc::lsetxattr(
                c(&p("sym_rel")).as_ptr(),
                c"user.nb".as_ptr(),
                v.as_ptr().cast(),
                v.len(),
                0,
            );
            fact("lsetxattr_user_on_symlink", &describe(r as i64));
            let r = libc::setxattr(
                c(&d).as_ptr(),
                c"user.nb".as_ptr(),
                v.as_ptr().cast(),
                v.len(),
                0,
            );
            fact("setxattr_user_on_dir", &describe(r as i64));

            // Unix socket bound inside the data dir.
            let s = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
            let mut addr: libc::sockaddr_un = std::mem::zeroed();
            addr.sun_family = libc::AF_UNIX as _;
            let sp = p("sock");
            let short = sp.len() < addr.sun_path.len();
            fact(
                "unix_socket_path_fits_sun_path",
                &format!("{short} (len {})", sp.len()),
            );
            if short {
                for (i, b) in sp.bytes().enumerate() {
                    addr.sun_path[i] = b as _;
                }
                let r = libc::bind(
                    s,
                    (&addr as *const libc::sockaddr_un).cast(),
                    std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
                );
                fact("unix_socket_bind", &describe(r as i64));
                fact("unix_socket_listen", &describe(libc::listen(s, 4) as i64));
                let cfd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                let r = libc::connect(
                    cfd,
                    (&addr as *const libc::sockaddr_un).cast(),
                    std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
                );
                fact("unix_socket_connect", &describe(r as i64));
            }
            let sq = libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0);
            fact("unix_seqpacket_socket", &describe(sq as i64));
            // Abstract namespace.
            let s2 = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
            let mut a2: libc::sockaddr_un = std::mem::zeroed();
            a2.sun_family = libc::AF_UNIX as _;
            for (i, b) in b"nb-s3-abstract".iter().enumerate() {
                a2.sun_path[i + 1] = *b as _;
            }
            let r = libc::bind(s2, (&a2 as *const libc::sockaddr_un).cast(), 2 + 1 + 14);
            fact("unix_socket_bind_abstract", &describe(r as i64));

            // fd passing.
            let mut sv = [0i32; 2];
            libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0, sv.as_mut_ptr());
            let mfd = libc::syscall(libc::SYS_memfd_create, c"s3".as_ptr(), 0) as i32;
            fact("memfd_create", &describe(mfd as i64));
            let mut cbuf = [0u8; 64];
            let mut iov = libc::iovec {
                iov_base: b"x".as_ptr() as *mut _,
                iov_len: 1,
            };
            let mut msg: libc::msghdr = std::mem::zeroed();
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = cbuf.as_mut_ptr().cast();
            msg.msg_controllen = libc::CMSG_SPACE(4) as _;
            let cm = libc::CMSG_FIRSTHDR(&msg);
            (*cm).cmsg_level = libc::SOL_SOCKET;
            (*cm).cmsg_type = libc::SCM_RIGHTS;
            (*cm).cmsg_len = libc::CMSG_LEN(4) as _;
            *(libc::CMSG_DATA(cm) as *mut i32) = mfd;
            fact(
                "sendmsg_scm_rights_memfd",
                &describe(libc::sendmsg(sv[0], &msg, 0) as i64),
            );
            let mut rb = [0u8; 8];
            let mut riov = libc::iovec {
                iov_base: rb.as_mut_ptr().cast(),
                iov_len: 8,
            };
            let mut rc = [0u8; 64];
            let mut rmsg: libc::msghdr = std::mem::zeroed();
            rmsg.msg_iov = &mut riov;
            rmsg.msg_iovlen = 1;
            rmsg.msg_control = rc.as_mut_ptr().cast();
            rmsg.msg_controllen = rc.len() as _;
            let r = libc::recvmsg(sv[1], &mut rmsg, 0);
            let got = !libc::CMSG_FIRSTHDR(&rmsg).is_null();
            fact(
                "recvmsg_scm_rights",
                &format!("{} fd_received={got}", describe(r as i64)),
            );
            let mut cred: libc::ucred = std::mem::zeroed();
            let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            let r = libc::getsockopt(
                sv[1],
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            );
            fact(
                "so_peercred",
                &format!(
                    "{} pid_matches={}",
                    describe(r as i64),
                    cred.pid == libc::getpid()
                ),
            );

            // Shared writable mapping of a data file (metadata table design).
            let fd = libc::open(
                c(&p("shared")).as_ptr(),
                libc::O_RDWR | libc::O_CREAT,
                0o600,
            );
            libc::ftruncate(fd, 1 << 20);
            let m = libc::mmap(
                std::ptr::null_mut(),
                1 << 20,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            fact(
                "mmap_shared_rw_data_file",
                &describe(if m == libc::MAP_FAILED { -1 } else { 0 }),
            );

            // Sparse files and allocation.
            let fd = libc::open(
                c(&p("sparse")).as_ptr(),
                libc::O_RDWR | libc::O_CREAT,
                0o600,
            );
            libc::ftruncate(fd, 1 << 30);
            let mut st: libc::stat = std::mem::zeroed();
            libc::fstat(fd, &mut st);
            fact("sparse_1GiB_blocks_used", &format!("{}", st.st_blocks));
            fact(
                "fallocate",
                &describe(libc::fallocate(fd, 0, 0, 1 << 16) as i64),
            );
            fact(
                "flock",
                &describe(libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) as i64),
            );
            let fd = libc::open(c(&d).as_ptr(), libc::O_TMPFILE | libc::O_RDWR, 0o600);
            fact("o_tmpfile", &describe(fd as i64));

            // Ownership and modes.
            fact(
                "chown_to_self",
                &describe(
                    libc::chown(c(&p("file")).as_ptr(), libc::getuid(), libc::getgid()) as i64,
                ),
            );
            fact(
                "chown_to_root",
                &describe(libc::chown(c(&p("file")).as_ptr(), 0, 0) as i64),
            );
            fact(
                "chown_to_other_app_uid",
                &describe(libc::chown(c(&p("file")).as_ptr(), 10001, 10001) as i64),
            );
            fact(
                "chmod_000",
                &describe(libc::chmod(c(&p("file")).as_ptr(), 0) as i64),
            );
            fact(
                "open_after_chmod_000",
                &describe(libc::open(c(&p("file")).as_ptr(), libc::O_RDONLY) as i64),
            );
            fact(
                "chmod_setuid_4755",
                &describe(libc::chmod(c(&p("file")).as_ptr(), 0o4755) as i64),
            );
            libc::stat(c(&p("file")).as_ptr(), &mut st);
            fact("mode_after_4755", &format!("{:o}", st.st_mode & 0o7777));
            fact("uid_gid", &format!("{} {}", libc::getuid(), libc::getgid()));
        }

        // Names.
        fact(
            "name_255_bytes",
            &io(std::fs::write(p(&"n".repeat(255)), b"")),
        );
        fact(
            "name_256_bytes",
            &io(std::fs::write(p(&"n".repeat(256)), b"")),
        );
        fact(
            "name_with_colon_backslash",
            &io(std::fs::write(p("a:b\\c"), b"")),
        );
        fact("name_utf8", &io(std::fs::write(p("ünïcödé-日本"), b"")));
        std::fs::write(p("Case"), b"upper").unwrap();
        std::fs::write(p("case"), b"lower").unwrap();
        fact(
            "case_sensitive",
            &format!("{}", std::fs::read(p("Case")).unwrap() == b"upper"),
        );
        let mut deep = d.clone();
        let mut depth = 0;
        while deep.len() < 4000 {
            deep.push_str("/dddddddddddddddddddd");
            if std::fs::create_dir(&deep).is_err() {
                break;
            }
            depth += 1;
        }
        fact(
            "deep_path_reached",
            &format!("{} bytes ({depth} levels)", deep.len()),
        );
        fact(
            "rename_over_existing",
            &io(std::fs::rename(p("Case"), p("case"))),
        );
        fact(
            "inode_stable_u64",
            &format!(
                "{}",
                std::fs::metadata(p("case")).map(|m| m.ino()).unwrap_or(0)
            ),
        );

        let _ = std::fs::remove_dir_all(&d);
        check(true, "spike completed");
        finish()
    }
}

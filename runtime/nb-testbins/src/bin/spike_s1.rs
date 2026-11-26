//! Spike S1: which ways of running guest code does the app sandbox allow?
//! Reports facts; see docs/spikes/S1.md for the collected matrix.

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
    use std::os::unix::fs::PermissionsExt;
    use std::ptr;

    const CHILD_EXIT: i32 = 42;

    fn cstr(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    /// fork, run `f` in the child (which must not return), report how it ended.
    fn in_child(f: impl FnOnce()) -> String {
        // SAFETY: the child only calls async-signal-safe functions via `f` and _exit.
        unsafe {
            let pid = libc::fork();
            if pid == 0 {
                f();
                libc::_exit(100 + (*libc::__errno() & 0x7f) % 100);
            }
            let mut st = 0;
            libc::waitpid(pid, &mut st, 0);
            if libc::WIFSIGNALED(st) {
                format!("KILLED signal {}", libc::WTERMSIG(st))
            } else if libc::WEXITSTATUS(st) == CHILD_EXIT {
                "ok".into()
            } else {
                format!("FAIL exit {} (100+errno)", libc::WEXITSTATUS(st))
            }
        }
    }

    fn exec(argv: &[&str]) -> String {
        let c: Vec<CString> = argv.iter().map(|a| cstr(a)).collect();
        let mut p: Vec<*const libc::c_char> = c.iter().map(|a| a.as_ptr()).collect();
        p.push(ptr::null());
        // SAFETY: argv is a valid null-terminated array of C strings.
        in_child(|| unsafe {
            libc::execv(p[0], p.as_ptr());
        })
    }

    fn mmap_file(
        path: &str,
        open_flags: i32,
        prot: i32,
        flags: i32,
    ) -> (*mut libc::c_void, String) {
        // SAFETY: plain open/mmap with checked results.
        unsafe {
            let fd = libc::open(cstr(path).as_ptr(), open_flags);
            if fd < 0 {
                return (libc::MAP_FAILED, describe(-1));
            }
            let p = libc::mmap(ptr::null_mut(), 4096, prot, flags, fd, 0);
            let d = describe(if p == libc::MAP_FAILED { -1 } else { 0 });
            libc::close(fd);
            (p, d)
        }
    }

    fn mprotect(p: *mut libc::c_void, prot: i32) -> String {
        if p == libc::MAP_FAILED {
            return "skipped".into();
        }
        // SAFETY: p is a live one-page mapping.
        describe(unsafe { libc::mprotect(p, 4096, prot) } as i64)
    }

    pub fn main() {
        if std::env::args().nth(1).as_deref() == Some("child") {
            std::process::exit(CHILD_EXIT);
        }
        let data = std::env::var("NB_DATA_DIR").unwrap_or_else(|_| ".".into());
        let native = std::env::var("NB_NATIVE_DIR").unwrap_or_else(|_| ".".into());
        let is64 = cfg!(target_pointer_width = "64");
        let me = std::env::current_exe().unwrap();
        let me_s = me.to_str().unwrap();

        fact(
            "target_sdk",
            &std::env::var("NB_TARGET_SDK").unwrap_or_else(|_| "n/a".into()),
        );
        fact("arch", std::env::consts::ARCH);
        fact(
            "selinux_context",
            std::fs::read_to_string("/proc/self/attr/current")
                .unwrap_or_default()
                .trim_end_matches('\0'),
        );

        let copy = format!("{data}/s1_copy");
        std::fs::copy(&me, &copy).unwrap();
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755)).unwrap();

        // 1. Direct execution.
        fact("execve_native_lib_dir", &exec(&[me_s, "child"]));
        fact("execve_app_data", &exec(&[&copy, "child"]));
        let linker = if is64 {
            "/system/bin/linker64"
        } else {
            "/system/bin/linker"
        };
        fact(
            "execve_system_linker_with_app_data_file",
            &exec(&[linker, &copy, "child"]),
        );
        let _ = native;

        // 2. memfd execution.
        // SAFETY: raw syscalls with valid arguments; results checked.
        unsafe {
            let mfd = libc::syscall(libc::SYS_memfd_create, cstr("s1").as_ptr(), 0) as i32;
            fact("memfd_create", &describe(mfd as i64));
            if mfd >= 0 {
                let bytes = std::fs::read(&me).unwrap();
                libc::write(mfd, bytes.as_ptr().cast(), bytes.len());
                let path = format!("/proc/self/fd/{mfd}");
                fact("execve_memfd", &exec(&[&path, "child"]));
                let p = libc::mmap(
                    ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_EXEC,
                    libc::MAP_PRIVATE,
                    mfd,
                    0,
                );
                fact(
                    "mmap_memfd_rx",
                    &describe(if p == libc::MAP_FAILED { -1 } else { 0 }),
                );
            }
        }

        // 3. File-backed executable mappings from app data.
        let (_, d) = mmap_file(
            &copy,
            libc::O_RDONLY,
            libc::PROT_READ | libc::PROT_EXEC,
            libc::MAP_PRIVATE,
        );
        fact("mmap_app_data_file_rx", &d);
        let (p, d) = mmap_file(&copy, libc::O_RDONLY, libc::PROT_READ, libc::MAP_PRIVATE);
        fact("mmap_app_data_file_r", &d);
        fact(
            "mprotect_app_data_file_r_to_rx",
            &mprotect(p, libc::PROT_READ | libc::PROT_EXEC),
        );
        let (p, d) = mmap_file(
            &copy,
            libc::O_RDONLY,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE,
        );
        fact("mmap_app_data_file_rw_private", &d);
        if p != libc::MAP_FAILED {
            // SAFETY: private writable page; forces a copy-on-write.
            unsafe { *(p as *mut u8) = 0x7f };
        }
        fact(
            "mprotect_modified_file_page_to_rx (execmod)",
            &mprotect(p, libc::PROT_READ | libc::PROT_EXEC),
        );
        let (_, d) = mmap_file(
            &copy,
            libc::O_RDONLY,
            libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
            libc::MAP_PRIVATE,
        );
        fact("mmap_app_data_file_rwx_private", &d);

        // 4. Same for a file in the native library directory (apk_data_file).
        let (p, d) = mmap_file(
            me_s,
            libc::O_RDONLY,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE,
        );
        fact("mmap_native_lib_rw_private", &d);
        if p != libc::MAP_FAILED {
            // SAFETY: private writable page.
            unsafe { *(p as *mut u8) = 0x7f };
        }
        fact(
            "mprotect_modified_native_lib_page_to_rx (execmod)",
            &mprotect(p, libc::PROT_READ | libc::PROT_EXEC),
        );

        // 5. Anonymous memory.
        // SAFETY: anonymous mappings with checked results.
        unsafe {
            let anon = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS;
            let p = libc::mmap(
                ptr::null_mut(),
                4096,
                libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                anon,
                -1,
                0,
            );
            fact(
                "mmap_anon_rwx (execmem)",
                &describe(if p == libc::MAP_FAILED { -1 } else { 0 }),
            );
            let p = libc::mmap(
                ptr::null_mut(),
                4096,
                libc::PROT_READ | libc::PROT_WRITE,
                anon,
                -1,
                0,
            );
            fact(
                "mprotect_anon_rw_to_rx",
                &mprotect(p, libc::PROT_READ | libc::PROT_EXEC),
            );
            fact(
                "mprotect_anon_rx_to_rw",
                &mprotect(p, libc::PROT_READ | libc::PROT_WRITE),
            );
            fact(
                "mprotect_anon_rw_to_rx_again",
                &mprotect(p, libc::PROT_READ | libc::PROT_EXEC),
            );
        }

        let _ = std::fs::remove_file(&copy);
        check(true, "spike completed");
        finish()
    }
}

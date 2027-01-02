//! Development launcher (cards U1 and U2).
//!
//!   nb-run extract <rootfs.tar> <container-dir> [--rom <rom.json>]
//!   nb-run run <container-dir> [--uid N] [--trace] [--trace-binder] [--boot] [--gpu] [--gles3] [--su] [--block-ads] [--sensors accel,gyro,mag]
//!              [--gps LAT,LNG,ALT | --gps-host] [--display WxH@DPI] -- <guest program> [args...]
//!
//!   nb-run input <container-dir> tap X Y | swipe X1 Y1 X2 Y2 [MS] | key CODE
//!   nb-run fbinfo <container-dir> [SECONDS]
//!
//! `input` and `fbinfo` talk to a running guest's supervisor the way the
//! app's display does (`nb_supervisor::hostcli`).
//!
//! `extract` unpacks a rootfs archive per docs/specs/container-layout.md and
//! metadb.md. `run` builds the initial process state and starts the guest
//! program through the loader.
//!
//! With `--boot` the command starts a fresh guest and stays as its
//! supervisor: it forks, the child becomes the guest's first process, and
//! the parent runs the binder broker until that process exits
//! (`nb_supervisor::broker`). Without it the command replaces itself with the
//! guest program, which joins whatever guest is already running.

#[cfg(not(target_os = "android"))]
fn main() {}

#[cfg(target_os = "android")]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let r = match args.get(1).map(String::as_str) {
        Some("extract") if args.len() == 4 => android::extract(&args[2], &args[3], None),
        Some("extract") if args.len() == 6 && args[4] == "--rom" => {
            android::extract(&args[2], &args[3], Some(&args[5]))
        }
        Some("run") if args.len() >= 5 => android::run(&args[2..]),
        Some("input") if args.len() >= 4 => nb_supervisor::hostcli::input(&args[2], &args[3..]),
        Some("fbinfo") if args.len() >= 3 => nb_supervisor::hostcli::fbinfo(&args[2], &args[3..]),
        Some("clip") if args.len() >= 3 => nb_supervisor::hostcli::clip(&args[2], &args[3..]),
        Some("rom") if args.len() >= 5 && args[2] == "import" => android::rom_import(&args[3..]),
        Some("delete") if args.len() == 3 => nb_supervisor::rmtree::remove_tree(std::path::Path::new(&args[2]))
            .map_err(|e| format!("delete {}: {e}", args[2])),
        _ => Err("usage: nb-run extract <tar> <dir> [--rom <rom.json>] | nb-run run <dir> [--uid N] [--trace] -- <program> [args...] \
                  | nb-run input <dir> tap X Y | swipe X1 Y1 X2 Y2 [MS] | key CODE [CODE...] | text TEXT \
                  | nb-run fbinfo <dir> [SECONDS] | nb-run clip <dir> [get | set TEXT | wait SECONDS] \
                  | nb-run rom import <package|-> <roms-dir> [--allow-unsigned] [--size BYTES] \
                  | nb-run delete <dir>"
            .into()),
    };
    if let Err(e) = r {
        eprintln!("nb-run: {e}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "android")]
mod android {
    use nb_abi::devipc::Display;
    use nb_abi::*;
    use std::ffi::{CString, OsStr};
    use std::fs;
    use std::io::{self, Read};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Component, Path, PathBuf};

    type Res<T> = Result<T, String>;

    fn ctx<T>(r: io::Result<T>, what: &str, p: &Path) -> Res<T> {
        r.map_err(|e| format!("{what} {}: {e}", p.display()))
    }

    fn cpath(p: &Path) -> CString {
        CString::new(p.as_os_str().as_bytes()).expect("path contains NUL")
    }

    fn set_meta(p: &Path, m: &Meta) -> Res<()> {
        let b = meta_encode(m);
        // SAFETY: valid path, name and value buffers.
        let r = unsafe {
            libc::lsetxattr(
                cpath(p).as_ptr(),
                META_XATTR.as_ptr(),
                b.as_ptr().cast(),
                b.len(),
                0,
            )
        };
        if r != 0 {
            return Err(format!(
                "setxattr {}: {}",
                p.display(),
                io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    /// Gives a file the SELinux label the guest sees (the shim's `xattr`).
    fn set_label(p: &Path, label: &str) -> Res<()> {
        let value = cpath(Path::new(label));
        // SAFETY: valid path, name and value buffers.
        let r = unsafe {
            libc::lsetxattr(
                cpath(p).as_ptr(),
                c"user.nb.security.selinux".as_ptr(),
                value.as_ptr().cast(),
                value.as_bytes_with_nul().len(),
                0,
            )
        };
        if r != 0 {
            let e = io::Error::last_os_error();
            return Err(format!("label {}: {e}", p.display()));
        }
        Ok(())
    }

    /// Android 14's system_server looks at what bpfloader pinned for 464XLAT
    /// (owners, modes and labels), and at the program that uses it, and
    /// aborts when anything differs. `pins` holds the maps (bpfmaps.rs),
    /// which the guest sees as /sys/fs/bpf; the programs are empty files.
    fn label_bpf(dir: &Path, pins: &Path) -> Res<()> {
        const SYSTEM: u32 = 1000;
        let shared = pins.join("net_shared");
        ctx(fs::create_dir_all(&shared), "create", &shared)?;
        for prog in [
            "egress4_clat_rawip",
            "ingress6_clat_rawip",
            "ingress6_clat_ether",
        ] {
            let p = shared.join(format!("prog_clatd_schedcls_{prog}"));
            ctx(fs::write(&p, b""), "write", &p)?;
        }
        for (d, label) in [
            (pins, "u:object_r:fs_bpf:s0"),
            (&shared, "u:object_r:fs_bpf_net_shared:s0"),
        ] {
            let all = Meta {
                mode: 0o1777,
                ..Meta::default()
            };
            set_meta(d, &all)?;
            set_label(d, label)?;
            for e in ctx(fs::read_dir(d), "read", d)?.flatten() {
                if !e.file_type().is_ok_and(|t| t.is_file()) {
                    continue;
                }
                let prog = e.file_name().to_string_lossy().starts_with("prog_");
                let m = Meta {
                    mode: if prog { 0o440 } else { 0o660 },
                    gid: SYSTEM,
                    ..Meta::default()
                };
                set_meta(&e.path(), &m)?;
                set_label(&e.path(), label)?;
            }
        }
        let clatd = dir.join("root/apex/com.android.tethering/bin/for-system/clatd");
        if clatd.exists() {
            set_label(&clatd, "u:object_r:clatd_exec:s0")?;
        }
        Ok(())
    }

    /// Guest paths that are served by the host (SP3 section 4).
    const HOST_BINDINGS: &[&str] = &[
        "/proc",
        "/sys",
        "/dev/null",
        "/dev/zero",
        "/dev/full",
        "/dev/random",
        "/dev/urandom",
        "/dev/tty",
        "/dev/ptmx",
        "/dev/pts",
    ];

    /// The guest's power supplies until the app writes the phone's values
    /// (container-layout.md section 2.3; the app's BatterySync writes the
    /// same files): a full battery on mains power.
    const POWER_SUPPLY_DEFAULTS: &[(&str, &[(&str, &str)])] = &[
        ("ac", &[("type", "Mains\n"), ("online", "1\n")]),
        ("usb", &[("type", "USB\n"), ("online", "0\n")]),
        (
            "battery",
            &[
                ("type", "Battery\n"),
                ("present", "1\n"),
                ("status", "Full\n"),
                ("health", "Good\n"),
                ("capacity", "100\n"),
                ("technology", "Li-ion\n"),
                ("voltage_now", "4200000\n"),
                ("temp", "250\n"),
            ],
        ),
    ];

    /// Joins an archive entry name onto `root`, rejecting anything that could escape it.
    fn safe_join(root: &Path, name: &Path) -> Res<PathBuf> {
        let mut out = root.to_path_buf();
        for c in name.components() {
            match c {
                Component::CurDir => {}
                Component::Normal(s) => out.push(s),
                _ => return Err(format!("unsafe path in archive: {}", name.display())),
            }
        }
        Ok(out)
    }

    /// Lexically normalises an absolute guest path and maps it to the host.
    fn guest_to_host(root: &Path, guest: &[u8]) -> PathBuf {
        let mut norm = [0u8; PATH_MAX + 1];
        let n = match nb_shim::path::normalize(guest, &mut norm) {
            Ok(n) => n.len,
            Err(_) => return PathBuf::from(OsStr::from_bytes(guest)),
        };
        let g = &norm[..n];
        let s = std::str::from_utf8(g).unwrap_or("");
        if HOST_BINDINGS
            .iter()
            .any(|b| s == *b || s.starts_with(&format!("{b}/")))
        {
            return PathBuf::from(OsStr::from_bytes(g));
        }
        if g == b"/" {
            return root.to_path_buf();
        }
        let mut p = root.as_os_str().as_bytes().to_vec();
        p.extend_from_slice(g);
        PathBuf::from(OsStr::from_bytes(&p))
    }

    /// `nb-run rom import <package|-> <roms-dir> [--allow-unsigned]
    /// [--size BYTES]` (card K5): imports a ROM package (`-`: from
    /// standard input; `--size` is then the package's length, for
    /// progress). Prints `progress <rootfs bytes done> <total>` lines,
    /// then `imported <id> verified|unverified`. Exit status: 0 imported;
    /// 2 not signed (import again with `--allow-unsigned` once the user
    /// agreed); 3 wrong signature; 4 already installed; 1 anything else.
    pub fn rom_import(args: &[String]) -> Res<()> {
        use nb_supervisor::rompkg::{self, ImportError, Trust};
        use std::io::Write;
        let (src, roms) = (&args[0], Path::new(&args[1]));
        let allow_unsigned = args.iter().any(|a| a == "--allow-unsigned");
        let reader: Box<dyn Read> = if src == "-" {
            Box::new(io::stdin().lock())
        } else {
            Box::new(ctx(fs::File::open(src), "open", Path::new(src))?)
        };
        let mut last_pct = u64::MAX;
        let r = rompkg::import(
            io::BufReader::with_capacity(1 << 20, reader),
            roms,
            rompkg::PROJECT_KEY,
            allow_unsigned,
            |done, total| {
                let pct = (done * 100).checked_div(total).unwrap_or(100);
                if pct != last_pct {
                    last_pct = pct;
                    println!("progress {done} {total}");
                    let _ = io::stdout().flush();
                }
            },
        );
        match r {
            Ok((m, trust)) => {
                let t = if trust == Trust::Verified {
                    "verified"
                } else {
                    "unverified"
                };
                println!("imported {} {t}", m.id);
                Ok(())
            }
            Err(e) => {
                eprintln!("nb-run: {e}");
                std::process::exit(match e {
                    ImportError::Unsigned => 2,
                    ImportError::BadSignature(_) => 3,
                    ImportError::Exists(_) => 4,
                    _ => 1,
                })
            }
        }
    }

    /// The container's copy of its ROM's manifest (card E0): the boot reads
    /// the profile, boot properties and environment from it.
    const ROM_COPY: &str = "rom.json";

    /// The ROM's precompiled files in the container, one guest path per
    /// line relative to root/ (rompkg::precompiled_path): what
    /// repair_precompiled checks before a boot.
    const PRECOMPILED: &str = "precompiled";

    /// A rootfs archive: zstd-compressed for ROMs (container-layout.md
    /// section 3), plain tar for development images.
    fn open_rootfs(tar_path: &Path) -> Res<tar::Archive<Box<dyn Read>>> {
        let file = ctx(fs::File::open(tar_path), "open", tar_path)?;
        let buffered = io::BufReader::with_capacity(1 << 20, file);
        let reader: Box<dyn Read> = if tar_path.extension().is_some_and(|e| e == "zst") {
            Box::new(
                ruzstd::decoding::StreamingDecoder::new(buffered)
                    .map_err(|e| format!("{}: not a zstd archive: {e}", tar_path.display()))?,
            )
        } else {
            Box::new(buffered)
        };
        Ok(tar::Archive::new(reader))
    }

    /// A regular file from the archive at `dst`, with its mode and owner.
    fn write_entry(e: &mut impl Read, dst: &Path, meta: &Meta) -> Res<()> {
        let mut out = ctx(fs::File::create(dst), "create", dst)?;
        io::copy(e, &mut out).map_err(|x| format!("write {}: {x}", dst.display()))?;
        let rm = real_mode(meta.mode, false) as u32;
        ctx(
            fs::set_permissions(dst, fs::Permissions::from_mode(rm)),
            "chmod",
            dst,
        )?;
        set_meta(dst, meta)
    }

    fn entry_meta(h: &tar::Header) -> Meta {
        Meta {
            kind: META_KIND_REAL,
            mode: (h.mode().unwrap_or(0o644) & 0o7777) as u16,
            uid: h.uid().unwrap_or(0) as u32,
            gid: h.gid().unwrap_or(0) as u32,
            rdev: 0,
            nlink: 0,
        }
    }

    fn write_list(dir: &Path, names: &[PathBuf]) -> Res<()> {
        let mut text = String::new();
        for n in names {
            text.push_str(&n.to_string_lossy());
            text.push('\n');
        }
        let tmp = dir.join(format!("{PRECOMPILED}.tmp"));
        ctx(fs::write(&tmp, text), "write", &tmp)?;
        ctx(fs::rename(&tmp, dir.join(PRECOMPILED)), "rename", &tmp)
    }

    /// The container's own copies of its precompiled files, zstd-compressed,
    /// each with the original's guest metadata. ART Service's cleanup does
    /// not look here (no `oat/<isa>/` directory, no `.odex` name), and the
    /// copies let a container restore its files when the installed ROM is
    /// a later build than the one it was made from. (Hard links would take
    /// no space, but SELinux denies apps `link` in their data.)
    const KEEP: &str = "precompiled.keep";

    /// A precompiled file's name in KEEP: its path with `/` as `%`.
    fn keep_name(rel: &str) -> String {
        format!("{}.zst", rel.replace('/', "%"))
    }

    /// Copies the guest metadata and the host mode from one file to another.
    fn copy_meta(from: &Path, to: &Path) -> Res<()> {
        let mut buf = [0u8; 64];
        // SAFETY: valid path, name and buffer of the given length.
        let n = unsafe {
            libc::lgetxattr(
                cpath(from).as_ptr(),
                META_XATTR.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
            )
        };
        if n < 0 {
            return Err(format!(
                "getxattr {}: {}",
                from.display(),
                io::Error::last_os_error()
            ));
        }
        // SAFETY: valid path, name and value buffer.
        let r = unsafe {
            libc::lsetxattr(
                cpath(to).as_ptr(),
                META_XATTR.as_ptr(),
                buf.as_ptr().cast(),
                n as usize,
                0,
            )
        };
        if r != 0 {
            return Err(format!(
                "setxattr {}: {}",
                to.display(),
                io::Error::last_os_error()
            ));
        }
        let perm = ctx(fs::metadata(from), "stat", from)?.permissions();
        ctx(fs::set_permissions(to, perm), "chmod", to)
    }

    /// Writes `dst` through a temporary file beside it, so that an
    /// interrupted write leaves no partial file under the final name.
    fn write_via_tmp(
        dst: &Path,
        meta_from: &Path,
        fill: impl FnOnce(&mut fs::File) -> Res<()>,
    ) -> Res<()> {
        let mut tmp = dst.as_os_str().to_owned();
        tmp.push(".nbtmp");
        let tmp = PathBuf::from(tmp);
        let mut out = ctx(fs::File::create(&tmp), "create", &tmp)?;
        let r = fill(&mut out)
            .and_then(|()| copy_meta(meta_from, &tmp))
            .and_then(|()| ctx(fs::rename(&tmp, dst), "rename", &tmp));
        if r.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        r
    }

    /// Restores each listed file missing from root/ from its copy in KEEP.
    /// Returns (restored, missing without a copy).
    fn restore_from_keep(dir: &Path, list: &str) -> Res<(u32, u32)> {
        let (root, keep) = (dir.join("root"), dir.join(KEEP));
        let (mut restored, mut missing) = (0u32, 0u32);
        for l in list.lines().filter(|l| !l.is_empty()) {
            let file = safe_join(&root, Path::new(l))?;
            if fs::symlink_metadata(&file).is_ok() {
                continue;
            }
            let kept = keep.join(keep_name(l));
            let Ok(src) = fs::File::open(&kept) else {
                missing += 1;
                continue;
            };
            // ART Service leaves the directories, but be sure.
            if let Some(parent) = file.parent() {
                ctx(fs::create_dir_all(parent), "mkdir", parent)?;
            }
            let r = write_via_tmp(&file, &kept, |out| {
                let mut z = ruzstd::decoding::StreamingDecoder::new(io::BufReader::new(src))
                    .map_err(|e| format!("{}: not a zstd file: {e}", kept.display()))?;
                ctx(io::copy(&mut z, out), "restore", &file).map(drop)
            });
            match r {
                Ok(()) => restored += 1,
                Err(e) => {
                    // A damaged copy: the ROM may still have the file.
                    eprintln!("nb-run: {e}");
                    let _ = fs::remove_file(&kept);
                    missing += 1;
                }
            }
        }
        Ok((restored, missing))
    }

    /// Copies each listed file present in root/ into KEEP if it has no
    /// copy yet. Returns how many it copied.
    fn back_up_precompiled(dir: &Path, list: &str) -> Res<u32> {
        use ruzstd::encoding::{CompressionLevel, compress};
        let (root, keep) = (dir.join("root"), dir.join(KEEP));
        let mut copied = 0;
        for l in list.lines().filter(|l| !l.is_empty()) {
            let kept = keep.join(keep_name(l));
            if fs::symlink_metadata(&kept).is_ok() {
                continue;
            }
            let file = safe_join(&root, Path::new(l))?;
            let Ok(src) = fs::File::open(&file) else {
                continue;
            };
            ctx(fs::create_dir_all(&keep), "mkdir", &keep)?;
            write_via_tmp(&kept, &file, |out| {
                let mut w = io::BufWriter::with_capacity(1 << 20, out);
                compress(
                    io::BufReader::with_capacity(1 << 20, src),
                    &mut w,
                    CompressionLevel::Fastest,
                );
                ctx(io::Write::flush(&mut w), "write", &kept)
            })?;
            copied += 1;
        }
        Ok(copied)
    }

    /// back_up_precompiled for a container whose list was just written; a
    /// failure only warns, as the files themselves are in place.
    fn back_up_listed(dir: &Path) {
        let r = ctx(
            fs::read_to_string(dir.join(PRECOMPILED)),
            "read",
            &dir.join(PRECOMPILED),
        )
        .and_then(|list| back_up_precompiled(dir, &list));
        if let Err(e) = r {
            eprintln!("nb-run: precompiled files not backed up: {e}");
        }
    }

    /// Restores the ROM's precompiled files that are missing from the
    /// container (rompkg::precompiled_path: Android 14's ART Service
    /// deletes them in its cleanup, and the guest's system then fails to
    /// start). First from the container's own copies (KEEP); then, for
    /// files without one, one pass over the installed ROM's rootfs, which
    /// must be the very one the container was made from: code compiled for
    /// another build of the boot image would not load. Afterwards it copies
    /// into KEEP every file that has no copy yet. Returns how many files it
    /// restored.
    fn repair_precompiled(dir: &Path) -> Res<u32> {
        use nb_supervisor::rompkg;
        let root = dir.join("root");
        let mut from_keep = 0;
        if let Ok(list) = fs::read_to_string(dir.join(PRECOMPILED)) {
            let (restored, missing) = restore_from_keep(dir, &list)?;
            if missing == 0 {
                back_up_listed(dir);
                return Ok(restored);
            }
            from_keep = restored;
        }
        // Development containers have no ROM to restore from.
        let Ok(copy) = fs::read(dir.join(ROM_COPY)) else {
            return Ok(from_keep);
        };
        let Ok(mine) = rompkg::parse_manifest(&copy) else {
            return Ok(from_keep);
        };
        // files/containers/<id> and files/roms/<rom id>.
        let rom_dir = match dir.parent().and_then(Path::parent) {
            Some(files) => files.join("roms").join(&mine.id),
            None => return Ok(from_keep),
        };
        let installed = fs::read(rom_dir.join("rom.json"))
            .ok()
            .and_then(|b| rompkg::parse_manifest(&b).ok());
        match installed {
            Some(m) if m.rootfs.sha256.eq_ignore_ascii_case(&mine.rootfs.sha256) => {}
            _ => {
                return Err(format!(
                    "precompiled files are missing and have no copy, and the installed \
                     ROM {} is not the build this virtual phone was made from",
                    mine.id
                ));
            }
        }
        let mut ar = open_rootfs(&rom_dir.join("rootfs.tar.zst"))?;
        let (mut names, mut restored) = (Vec::new(), 0u32);
        let entries = ar.entries().map_err(|e| format!("read archive: {e}"))?;
        for entry in entries {
            let mut e = entry.map_err(|e| format!("read archive: {e}"))?;
            if !matches!(
                e.header().entry_type(),
                tar::EntryType::Regular | tar::EntryType::Continuous
            ) {
                continue;
            }
            let name = e.path().map_err(|e| format!("bad name: {e}"))?.into_owned();
            let Some(rel) = rompkg::precompiled_path(&name) else {
                continue;
            };
            let dst = safe_join(&root, &rel)?;
            if fs::symlink_metadata(&dst).is_err() {
                // ART Service leaves the directories.
                if let Some(parent) = dst.parent() {
                    ctx(fs::create_dir_all(parent), "mkdir", parent)?;
                }
                let meta = entry_meta(e.header());
                write_entry(&mut e, &dst, &meta)?;
                restored += 1;
            }
            names.push(rel);
        }
        write_list(dir, &names)?;
        back_up_listed(dir);
        Ok(from_keep + restored)
    }

    pub fn extract(tar_path: &str, dir: &str, rom: Option<&str>) -> Res<()> {
        // Checked before anything is unpacked: a ROM this runtime cannot
        // boot makes no container.
        let rom = match rom {
            Some(p) => {
                let bytes = ctx(fs::read(p), "read", Path::new(p))?;
                nb_supervisor::profile::Rom::parse(&bytes)?;
                Some(bytes)
            }
            None => None,
        };
        let dir = Path::new(dir);
        ctx(fs::create_dir_all(dir), "create", dir)?;
        let dir = ctx(fs::canonicalize(dir), "resolve", dir)?;
        let root = dir.join("root");
        if root.exists() {
            return Err(format!(
                "{} already exists; delete the container first",
                root.display()
            ));
        }
        for sub in ["root", "links", "run", "log"] {
            ctx(fs::create_dir_all(dir.join(sub)), "create", &dir.join(sub))?;
        }
        // The process umask must not strip bits from the modes set below.
        // SAFETY: umask has no preconditions.
        unsafe { libc::umask(0) };

        let mut ar = open_rootfs(Path::new(tar_path))?;
        let (mut files, mut dirs, mut links) = (0u32, 0u32, 0u32);
        let mut precompiled = Vec::new();
        let entries = ar.entries().map_err(|e| format!("read archive: {e}"))?;
        for entry in entries {
            let mut e = entry.map_err(|e| format!("read archive: {e}"))?;
            let h = e.header().clone();
            let name = e.path().map_err(|e| format!("bad name: {e}"))?.into_owned();
            let dst = safe_join(&root, &name)?;
            let mode = (h.mode().unwrap_or(0o644) & 0o7777) as u16;
            let mut meta = Meta {
                kind: META_KIND_REAL,
                mode,
                uid: h.uid().unwrap_or(0) as u32,
                gid: h.gid().unwrap_or(0) as u32,
                rdev: 0,
                nlink: 0,
            };
            use tar::EntryType as T;
            match h.entry_type() {
                T::Directory => {
                    ctx(fs::create_dir_all(&dst), "mkdir", &dst)?;
                    let rm = real_mode(mode, true) as u32;
                    ctx(
                        fs::set_permissions(&dst, fs::Permissions::from_mode(rm)),
                        "chmod",
                        &dst,
                    )?;
                    set_meta(&dst, &meta)?;
                    dirs += 1;
                }
                T::Regular | T::Continuous => {
                    write_entry(&mut e, &dst, &meta)?;
                    if let Some(rel) = nb_supervisor::rompkg::precompiled_path(&name) {
                        precompiled.push(rel);
                    }
                    files += 1;
                }
                T::Symlink => {
                    let target = h.link_name_bytes().ok_or("symlink without target")?;
                    // Absolute targets are stored as host paths (SP3 section 5).
                    let stored = if target.first() == Some(&b'/') {
                        guest_to_host(&root, &target)
                    } else {
                        PathBuf::from(OsStr::from_bytes(&target))
                    };
                    let _ = fs::remove_file(&dst);
                    ctx(symlink(&stored, &dst), "symlink", &dst)?;
                    links += 1;
                }
                T::Char | T::Block => {
                    // Placeholder file carrying the device identity (SP4 section 6).
                    ctx(fs::File::create(&dst), "create", &dst)?;
                    meta.kind = if h.entry_type() == T::Char {
                        META_KIND_CHR
                    } else {
                        META_KIND_BLK
                    };
                    let (maj, min) = (
                        h.device_major().ok().flatten().unwrap_or(0),
                        h.device_minor().ok().flatten().unwrap_or(0),
                    );
                    meta.rdev = (min & 0xff) | (maj << 8) | ((min & !0xff) << 12);
                    set_meta(&dst, &meta)?;
                    files += 1;
                }
                T::Fifo => {
                    // SAFETY: valid path.
                    unsafe {
                        libc::mkfifo(cpath(&dst).as_ptr(), real_mode(mode, false) as libc::mode_t)
                    };
                    set_meta(&dst, &meta)?;
                }
                T::Link => {
                    return Err(format!(
                        "hard link entries are not supported yet: {}",
                        name.display()
                    ));
                }
                T::XGlobalHeader | T::XHeader | T::GNULongName | T::GNULongLink => {}
                other => {
                    return Err(format!(
                        "unsupported entry type {other:?}: {}",
                        name.display()
                    ));
                }
            }
        }

        // Mount points the guest expects, then the host-served ones as symlinks
        // so kernel-resolved paths land in the same place (SP3 section 4).
        for d in [
            "dev",
            "proc",
            "sys",
            "data",
            "cache",
            "mnt",
            "storage",
            "dev/socket",
            "tmp",
        ] {
            let p = root.join(d);
            if !p.exists() {
                ctx(fs::create_dir_all(&p), "mkdir", &p)?;
                set_meta(
                    &p,
                    &Meta {
                        mode: 0o755,
                        ..Meta::default()
                    },
                )?;
            }
        }
        for b in HOST_BINDINGS {
            let p = root.join(&b[1..]);
            if let Ok(md) = fs::symlink_metadata(&p) {
                if md.is_dir() {
                    let _ = fs::remove_dir(&p);
                } else {
                    let _ = fs::remove_file(&p);
                }
            }
            if fs::symlink_metadata(&p).is_err() {
                ctx(symlink(b, &p), "symlink", &p)?;
            }
        }
        if let Some(bytes) = rom {
            let copy = dir.join(ROM_COPY);
            ctx(fs::write(&copy, bytes), "write", &copy)?;
        }
        write_list(&dir, &precompiled)?;
        // The container's own copies, so a later ROM update cannot leave it
        // without them (KEEP).
        back_up_listed(&dir);
        println!(
            "extracted {files} files, {dirs} directories, {links} symlinks into {}",
            root.display()
        );
        Ok(())
    }

    /// The container's profile: its copy of the ROM's manifest, or, for a
    /// container made before card E0, the Android 7.1 profile it had.
    fn container_rom(dir: &Path) -> Res<nb_supervisor::profile::Rom> {
        let copy = dir.join(ROM_COPY);
        match fs::read(&copy) {
            Ok(bytes) => nb_supervisor::profile::Rom::parse(&bytes),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Ok(nb_supervisor::profile::Rom::legacy())
            }
            Err(e) => Err(format!("read {}: {e}", copy.display())),
        }
    }

    /// Removes everything inside `p` without following symlinks.
    fn empty_dir(p: &Path) -> Res<()> {
        let Ok(entries) = fs::read_dir(p) else {
            return Ok(());
        };
        for e in entries.flatten() {
            let path = e.path();
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                // Directories the guest made unreadable for itself.
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
                empty_dir(&path)?;
                ctx(fs::remove_dir(&path), "remove", &path)?;
            } else {
                ctx(fs::remove_file(&path), "remove", &path)?;
            }
        }
        Ok(())
    }

    /// `<dir>/default.prop`: the image's `/default.prop` with the screen
    /// properties added. Init reads it before any service starts.
    ///
    /// - `qemu.sf.lcd_density` decides the density for both surfaceflinger
    ///   (overriding the display's xdpi, so the GPU renderer's fixed answer
    ///   does not matter) and the framework's `DisplayMetrics` (card K8).
    /// - `qemu.hw.mainkeys=0`: the guest draws its own navigation bar
    ///   (Back, Home, Recents), so the app's display can give the guest
    ///   the whole phone screen.
    ///
    /// The emulator sets these later, through `qemu-props`, which would
    /// race surfaceflinger and the window manager.
    ///
    /// The ROM's boot properties that are not on the kernel command line
    /// (card E0) come before them.
    fn write_default_prop(
        dir: &Path,
        d: &Display,
        props: &[(String, String)],
        api: u32,
    ) -> Res<()> {
        const OURS: [&str; 2] = ["qemu.sf.lcd_density=", "qemu.hw.mainkeys="];
        let image = fs::read_to_string(dir.join("root/default.prop")).unwrap_or_default();
        let mut text: String = image
            .lines()
            .filter(|l| !OURS.iter().any(|p| l.trim_start().starts_with(p)))
            .flat_map(|l| [l, "\n"])
            .collect();
        // ro. properties: the first value set stays, so here, before
        // everything else. The others go last (write_vendor_build_prop)
        // where the image has a vendor build.prop.
        let late = dir.join("root/vendor/build.prop").exists();
        let mine: Vec<_> = props
            .iter()
            .filter(|(k, _)| !late || k.starts_with("ro."))
            .collect();
        if !mine.is_empty() {
            text.push_str("# Nestbox: the ROM's boot properties\n");
            for (k, v) in mine {
                text.push_str(&format!("{k}={v}\n"));
            }
        }
        if api <= 19 {
            // Android 4.4's Ethernet tracker stops a DHCP client that was
            // never there when the network goes, and waits 5 s for init to
            // say so (network.md section 11).
            text.push_str("init.svc.dhcpcd_eth0=stopped\n");
        }
        text.push_str(&format!(
            "# Nestbox: the container's screen\nqemu.sf.lcd_density={}\nqemu.hw.mainkeys=0\n",
            d.dpi
        ));
        let path = dir.join("default.prop");
        ctx(fs::write(&path, text), "write", &path)
    }

    /// `CLOCK_BOOTTIME` in nanoseconds, as init's first stage reports it.
    fn boottime_ns() -> u64 {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: valid timespec.
        unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) };
        ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
    }

    /// `<dir>/vendor-build.prop`: the image's `/vendor/build.prop`, one of
    /// the last property files init loads (Android 8 and later), with the
    /// ROM's boot properties in it: a line of the image that sets one gets
    /// the ROM's value, and those that are not `ro.` and not there are
    /// added. Both override the image's (Android 9's sets
    /// `debug.stagefright.ccodec=4`; from Android 11 init lets a later file
    /// change an `ro.` property too, and Android 11's vendor sets
    /// `ro.apex.updatable` and `ro.product.first_api_level`). Bound over
    /// the original when written (the bindings below).
    ///
    /// With `all` (Android 12 and later, whose init reads `/default.prop`
    /// only in recovery) every boot property the image does not set, `ro.`
    /// ones included, and the screen properties of `write_default_prop` go
    /// here too. Without that, Android 13's `ro.hardware.egl` came only from
    /// the image's `on boot` action, which races surfaceflinger's start: in
    /// one boot of seven surfaceflinger found it unset, loaded ANGLE and
    /// crashed (card E11).
    ///
    /// Nestbox's Android 11 ROM sets `vendor.rild.libpath`, but its radio
    /// daemon is built to read `rild.libpath`. It gets that one too:
    /// without a library the daemon registers no `IRadio`, com.android.phone
    /// waits for it in its `onCreate` until it is killed, again and again,
    /// and the broadcasts for it (`BOOT_COMPLETED`) hold up everyone's.
    fn write_vendor_build_prop(
        dir: &Path,
        d: &Display,
        props: &[(String, String)],
        all: bool,
    ) -> Res<()> {
        let path = dir.join("vendor-build.prop");
        let _ = fs::remove_file(&path);
        let Ok(image) = fs::read_to_string(dir.join("root/vendor/build.prop")) else {
            return Ok(());
        };
        let value = |k: &str| props.iter().find(|(pk, _)| pk == k).map(|(_, v)| v);
        let (mut text, mut changed) = (String::new(), false);
        let mut seen = Vec::new();
        for line in image.lines() {
            let key = line
                .split_once('=')
                .map(|(k, _)| k.trim())
                .filter(|k| !k.starts_with('#'));
            match key.and_then(|k| value(k).map(|v| (k, v))) {
                Some((k, v)) => {
                    seen.push(k.to_string());
                    let new = format!("{k}={v}");
                    changed |= new != line;
                    text.push_str(&new);
                }
                None => text.push_str(line),
            }
            text.push('\n');
        }
        let late: Vec<_> = props
            .iter()
            .filter(|(k, _)| (all || !k.starts_with("ro.")) && !seen.contains(k))
            .collect();
        let image_value = |k: &str| {
            let of = |l: &'_ str| l.strip_prefix(k)?.strip_prefix('=').map(str::to_string);
            image.lines().find_map(of)
        };
        let ril = match image_value("rild.libpath") {
            None => image_value("vendor.rild.libpath"),
            Some(_) => None,
        };
        if !changed && late.is_empty() && ril.is_none() && !all {
            return Ok(());
        }
        if let Some(lib) = ril {
            text.push_str(&format!(
                "# Nestbox: for a radio daemon built without the vendor prefix\nrild.libpath={lib}\n"
            ));
        }
        if !late.is_empty() {
            text.push_str("# Nestbox: the ROM's boot properties\n");
            for (k, v) in late {
                text.push_str(&format!("{k}={v}\n"));
            }
        }
        if all {
            text.push_str(&format!(
                "# Nestbox: the container's screen\nqemu.sf.lcd_density={}\nqemu.hw.mainkeys=0\n",
                d.dpi
            ));
        }
        ctx(fs::write(&path, text), "write", &path)
    }

    /// Writes a file the guest is shown, at boot. A command that joins the
    /// running guest comes the same way, and leaves the file as it is: a
    /// rewrite empties it for a moment, for whoever reads it just then, and
    /// undoes what the guest wrote.
    fn put(boot: bool, path: &Path, contents: impl AsRef<[u8]>) -> Res<()> {
        if !boot && path.exists() {
            return Ok(());
        }
        ctx(fs::write(path, contents), "write", path)
    }

    /// Changes to one build of one of the image's own binaries, the guest
    /// file `guest`. The changed copy is `<dir>/patched/<name>`.
    struct Patch {
        guest: &'static str,
        name: &'static str,
        edits: &'static [Edit],
    }

    /// At `offset` in the file are the bytes `old`, whose start becomes `new`
    /// (or `new` is the longer: a function's whole body).
    struct Edit {
        offset: usize,
        old: &'static [u8],
        new: &'static [u8],
    }

    const ENCODER64: &str = "/vendor/lib64/lib_renderControl_enc.so";

    /// `ret`, for a function to return at once.
    const RET64: [u8; 8] = [0xc0, 0x03, 0x5f, 0xd6, 0x1f, 0x20, 0x03, 0xd5];
    /// `mov w0, #0; ret`.
    const ZERO64: [u8; 8] = [0x00, 0x00, 0x80, 0x52, 0xc0, 0x03, 0x5f, 0xd6];

    /// Android 11's rcUpdateColorBufferDMA (see [`PATCHES`]). Its mapper also
    /// sends a part of a buffer, from a window that is drawn by software: the
    /// rows of that part alone, with its place and size in x to height. Those
    /// go on as they are; a YUV buffer, of 1.5 bytes a pixel, goes as raw
    /// bytes. (Parts were refused before, and the window kept its old picture
    /// there.)
    const UPDATE64_11: [u8; 44] = [
        0x88, 0x7c, 0x05, 0x1b, // mul w8, w4, w5
        0xe9, 0x0b, 0x40, 0xb9, // ldr w9, [sp, #8]: pixels_size
        0x3f, 0x05, 0x08, 0x6b, // cmp w9, w8, lsl #1
        0xe2, 0x00, 0x00, 0x54, // b.hs the last one: two bytes a pixel or more
        0xe2, 0x03, 0x06, 0x2a, // mov w2, w6: x = format
        0xe3, 0x03, 0x07, 0x2a, // mov w3, w7: y = type
        0xe4, 0x03, 0x09, 0x2a, // mov w4, w9: width = pixels_size
        0x25, 0x00, 0x80, 0x52, // mov w5, #1: height
        0x26, 0x21, 0x83, 0x52, // mov w6, #0x1909: format = GL_LUMINANCE
        0x27, 0x80, 0x82, 0x52, // mov w7, #0x1401: type = GL_UNSIGNED_BYTE
        0xf9, 0xfb, 0xff, 0x17, // b rcUpdateColorBuffer's encoder
    ];

    /// Android 11 to 13's graphics mapper sends a buffer's pixels to the
    /// host as a guest physical address (rcUpdateColorBufferDMA after
    /// bindDmaDirectly), for the host to read the guest's memory. The
    /// renderer cannot: the memory is a memfd in the guest process
    /// (/dev/goldfish_address_space, card E11), and stopped at the call.
    ///
    /// The function that encodes that call becomes one that calls the
    /// encoder of rcUpdateColorBuffer, which sends the pixels in the stream,
    /// as a picture of `pixels_size` pixels of one byte: the exact size,
    /// also for YUV buffers. The renderer finds the pixels' format and type
    /// in x and y, which are otherwise 0 (`rcUpdateColorBuffer` there).
    ///
    /// The function that encodes rcReadColorBufferYUV returns at once. The
    /// mapper calls it before the CPU uses a YUV buffer, but only the CPU
    /// ever writes those, in memory every process has mapped, so what it
    /// would fetch is there already. It took more of a video decoder's time
    /// than decoding: 720p video stood still. So does the one that encodes
    /// rcColorBufferCacheFlush, called at each lock: the renderer has
    /// nothing to do for it and answers 0, but the wait took a tenth of the
    /// decoder's time.
    ///
    /// Each entry is one build of the library; the addresses are what its
    /// renderControl_encoder_context_t constructor stores at 0x118, 0xc8,
    /// 0x178 and 0xb8 (32-bit: 0x8c, 0x64, 0xbc and 0x5c).
    const PATCHES: &[Patch] = &[
        // Android 11, the emulator's image.
        Patch {
            guest: ENCODER64,
            name: "lib_renderControl_enc.so",
            edits: &[
                Edit {
                    offset: 0x6660,
                    old: &[0xff, 0xc3, 0x01, 0xd1, 0xfd, 0x7b, 0x03, 0xa9],
                    new: &ZERO64,
                },
                Edit {
                    offset: 0x7a44,
                    old: &[
                        0xff, 0x83, 0x02, 0xd1, 0xfd, 0x7b, 0x04, 0xa9, 0xfb, 0x2b, 0x00, 0xf9,
                        0xfa, 0x67, 0x06, 0xa9, 0xf8, 0x5f, 0x07, 0xa9, 0xf6, 0x57, 0x08, 0xa9,
                        0xf4, 0x4f, 0x09, 0xa9,
                    ],
                    new: &UPDATE64_11,
                },
                Edit {
                    offset: 0x922c,
                    old: &[0xff, 0x03, 0x02, 0xd1, 0xfd, 0x7b, 0x03, 0xa9],
                    new: &RET64,
                },
            ],
        },
        // Android 11, Nestbox's ROM.
        Patch {
            guest: ENCODER64,
            name: "lib_renderControl_enc.so",
            edits: &[
                Edit {
                    offset: 0x6600,
                    old: &[0xff, 0xc3, 0x01, 0xd1, 0xfd, 0x7b, 0x03, 0xa9],
                    new: &ZERO64,
                },
                Edit {
                    offset: 0x79e4,
                    old: &[
                        0xff, 0x83, 0x02, 0xd1, 0xfd, 0x7b, 0x04, 0xa9, 0xfb, 0x2b, 0x00, 0xf9,
                        0xfa, 0x67, 0x06, 0xa9, 0xf8, 0x5f, 0x07, 0xa9, 0xf6, 0x57, 0x08, 0xa9,
                        0xf4, 0x4f, 0x09, 0xa9,
                    ],
                    new: &UPDATE64_11,
                },
                Edit {
                    offset: 0x91cc,
                    old: &[0xff, 0x03, 0x02, 0xd1, 0xfd, 0x7b, 0x03, 0xa9],
                    new: &RET64,
                },
            ],
        },
        // Android 12.
        Patch {
            guest: ENCODER64,
            name: "lib_renderControl_enc.so",
            edits: &[
                Edit {
                    offset: 0x7dac,
                    old: &[0xff, 0x03, 0x02, 0xd1, 0xfd, 0x7b, 0x04, 0xa9],
                    new: &ZERO64,
                },
                Edit {
                    offset: 0x945c,
                    old: &[
                        0xff, 0xc3, 0x02, 0xd1, 0xfd, 0x7b, 0x05, 0xa9, 0xfb, 0x33, 0x00, 0xf9,
                        0xfa, 0x67, 0x07, 0xa9, 0xf8, 0x5f, 0x08, 0xa9, 0xf6, 0x57, 0x09, 0xa9,
                        0xf4, 0x4f, 0x0a, 0xa9,
                    ],
                    new: &[
                        0xe2, 0x03, 0x06, 0x2a, // mov w2, w6: x = format
                        0xe3, 0x03, 0x07, 0x2a, // mov w3, w7: y = type
                        0xe4, 0x0b, 0x40, 0xb9, // ldr w4, [sp, #8]: width = pixels_size
                        0x25, 0x00, 0x80, 0x52, // mov w5, #1: height
                        0x26, 0x21, 0x83, 0x52, // mov w6, #0x1909: format = GL_LUMINANCE
                        0x27, 0x80, 0x82, 0x52, // mov w7, #0x1401: type = GL_UNSIGNED_BYTE
                        0x74, 0xfb, 0xff, 0x17, // b rcUpdateColorBuffer's encoder
                    ],
                },
                Edit {
                    offset: 0xae80,
                    old: &[0xff, 0x03, 0x02, 0xd1, 0xfd, 0x7b, 0x04, 0xa9],
                    new: &RET64,
                },
            ],
        },
        // Android 13.
        Patch {
            guest: ENCODER64,
            name: "lib_renderControl_enc.so",
            edits: &[
                Edit {
                    offset: 0x7db8,
                    old: &[0xff, 0x03, 0x02, 0xd1, 0xfd, 0x7b, 0x04, 0xa9],
                    new: &ZERO64,
                },
                Edit {
                    offset: 0x9438,
                    old: &[
                        0xff, 0xc3, 0x02, 0xd1, 0xfd, 0x7b, 0x05, 0xa9, 0xfd, 0x43, 0x01, 0x91,
                        0xfb, 0x33, 0x00, 0xf9, 0xfa, 0x67, 0x07, 0xa9, 0xf8, 0x5f, 0x08, 0xa9,
                        0xf6, 0x57, 0x09, 0xa9,
                    ],
                    new: &[
                        0xe2, 0x03, 0x06, 0x2a, // mov w2, w6: x = format
                        0xe3, 0x03, 0x07, 0x2a, // mov w3, w7: y = type
                        0xe4, 0x0b, 0x40, 0xb9, // ldr w4, [sp, #8]: width = pixels_size
                        0x25, 0x00, 0x80, 0x52, // mov w5, #1: height
                        0x26, 0x21, 0x83, 0x52, // mov w6, #0x1909: format = GL_LUMINANCE
                        0x27, 0x80, 0x82, 0x52, // mov w7, #0x1401: type = GL_UNSIGNED_BYTE
                        0x7a, 0xfb, 0xff, 0x17, // b rcUpdateColorBuffer's encoder
                    ],
                },
                Edit {
                    offset: 0xae20,
                    old: &[0xff, 0x43, 0x02, 0xd1, 0xfd, 0x7b, 0x04, 0xa9],
                    new: &RET64,
                },
            ],
        },
        // Android 14, the emulator's image.
        Patch {
            guest: ENCODER64,
            name: "lib_renderControl_enc.so",
            edits: &[
                Edit {
                    offset: 0x13174,
                    old: &[0xff, 0x03, 0x02, 0xd1, 0xfd, 0x7b, 0x02, 0xa9],
                    new: &ZERO64,
                },
                Edit {
                    offset: 0x14a6c,
                    old: &[
                        0xff, 0xc3, 0x02, 0xd1, 0xfd, 0x7b, 0x05, 0xa9, 0xfc, 0x6f, 0x06, 0xa9,
                        0xfa, 0x67, 0x07, 0xa9, 0xf8, 0x5f, 0x08, 0xa9, 0xf6, 0x57, 0x09, 0xa9,
                        0xf4, 0x4f, 0x0a, 0xa9,
                    ],
                    new: &[
                        0xe2, 0x03, 0x06, 0x2a, // mov w2, w6: x = format
                        0xe3, 0x03, 0x07, 0x2a, // mov w3, w7: y = type
                        0xe4, 0x0b, 0x40, 0xb9, // ldr w4, [sp, #8]: width = pixels_size
                        0x25, 0x00, 0x80, 0x52, // mov w5, #1: height
                        0x26, 0x21, 0x83, 0x52, // mov w6, #0x1909: format = GL_LUMINANCE
                        0x27, 0x80, 0x82, 0x52, // mov w7, #0x1401: type = GL_UNSIGNED_BYTE
                        0xf0, 0xfa, 0xff, 0x17, // b rcUpdateColorBuffer's encoder
                    ],
                },
                Edit {
                    offset: 0x1683c,
                    old: &[0xff, 0x43, 0x02, 0xd1, 0xfd, 0x7b, 0x03, 0xa9],
                    new: &RET64,
                },
            ],
        },
        // Android 14, Nestbox's ROM.
        Patch {
            guest: ENCODER64,
            name: "lib_renderControl_enc.so",
            edits: &[
                Edit {
                    offset: 0x9174,
                    old: &[0xff, 0x03, 0x02, 0xd1, 0xfd, 0x7b, 0x02, 0xa9],
                    new: &ZERO64,
                },
                Edit {
                    offset: 0xaa6c,
                    old: &[
                        0xff, 0xc3, 0x02, 0xd1, 0xfd, 0x7b, 0x05, 0xa9, 0xfc, 0x6f, 0x06, 0xa9,
                        0xfa, 0x67, 0x07, 0xa9, 0xf8, 0x5f, 0x08, 0xa9, 0xf6, 0x57, 0x09, 0xa9,
                        0xf4, 0x4f, 0x0a, 0xa9,
                    ],
                    new: &[
                        0xe2, 0x03, 0x06, 0x2a, // mov w2, w6: x = format
                        0xe3, 0x03, 0x07, 0x2a, // mov w3, w7: y = type
                        0xe4, 0x0b, 0x40, 0xb9, // ldr w4, [sp, #8]: width = pixels_size
                        0x25, 0x00, 0x80, 0x52, // mov w5, #1: height
                        0x26, 0x21, 0x83, 0x52, // mov w6, #0x1909: format = GL_LUMINANCE
                        0x27, 0x80, 0x82, 0x52, // mov w7, #0x1401: type = GL_UNSIGNED_BYTE
                        0xf0, 0xfa, 0xff, 0x17, // b rcUpdateColorBuffer's encoder
                    ],
                },
                Edit {
                    offset: 0xc83c,
                    old: &[0xff, 0x43, 0x02, 0xd1, 0xfd, 0x7b, 0x03, 0xa9],
                    new: &RET64,
                },
            ],
        },
        // Android 15, the emulator's image and Nestbox's ROM (the same code).
        Patch {
            guest: ENCODER64,
            name: "lib_renderControl_enc.so",
            edits: &[
                Edit {
                    offset: 0xb190,
                    old: &[0xff, 0x03, 0x02, 0xd1, 0xfd, 0x7b, 0x02, 0xa9],
                    new: &ZERO64,
                },
                Edit {
                    offset: 0xca7c,
                    old: &[
                        0xff, 0xc3, 0x02, 0xd1, 0xfd, 0x7b, 0x05, 0xa9, 0xfc, 0x6f, 0x06, 0xa9,
                        0xfa, 0x67, 0x07, 0xa9, 0xf8, 0x5f, 0x08, 0xa9, 0xf6, 0x57, 0x09, 0xa9,
                        0xf4, 0x4f, 0x0a, 0xa9,
                    ],
                    new: &[
                        0xe2, 0x03, 0x06, 0x2a, // mov w2, w6: x = format
                        0xe3, 0x03, 0x07, 0x2a, // mov w3, w7: y = type
                        0xe4, 0x0b, 0x40, 0xb9, // ldr w4, [sp, #8]: width = pixels_size
                        0x25, 0x00, 0x80, 0x52, // mov w5, #1: height
                        0x26, 0x21, 0x83, 0x52, // mov w6, #0x1909: format = GL_LUMINANCE
                        0x27, 0x80, 0x82, 0x52, // mov w7, #0x1401: type = GL_UNSIGNED_BYTE
                        0xf4, 0xfa, 0xff, 0x17, // b rcUpdateColorBuffer's encoder
                    ],
                },
                Edit {
                    offset: 0xe854,
                    old: &[0xff, 0x43, 0x02, 0xd1, 0xfd, 0x7b, 0x03, 0xa9],
                    new: &RET64,
                },
            ],
        },
        // Android 11, Nestbox's ROM, 32-bit (Thumb): the codecs use it. The
        // same, but only x and y are in registers.
        Patch {
            guest: "/vendor/lib/lib_renderControl_enc.so",
            name: "lib_renderControl_enc-32.so",
            edits: &[
                Edit {
                    offset: 0x3564,
                    old: &[0x2d, 0xe9, 0xf0, 0x43],
                    new: &[0x00, 0x20, 0x70, 0x47], // movs r0, #0; bx lr
                },
                Edit {
                    offset: 0x3f00,
                    old: &[
                        0x2d, 0xe9, 0xf0, 0x4f, 0x89, 0xb0, 0x07, 0x46, 0x3d, 0x48, 0x78, 0x44,
                        0xd0, 0xf8, 0x00, 0xa0, 0xda, 0xf8, 0x00, 0x00, 0xdd, 0xf8, 0x5c, 0x80,
                        0x08, 0x90, 0xd7, 0xe9, 0x31, 0x94, 0xcd, 0xe9, 0x02, 0x21, 0x20, 0x46,
                        0xd4, 0xf8, 0x00, 0xb0,
                    ],
                    // As UPDATE64_11: parts of a buffer go on as they are.
                    new: &[
                        0x30, 0xb4, // push {r4, r5}
                        0xdd, 0xe9, 0x02, 0x45, // ldrd r4, r5, [sp, #8]: width, height
                        0x6c, 0x43, // muls r4, r5, r4
                        0x07, 0x9d, // ldr r5, [sp, #28]: pixels_size
                        0xb5, 0xeb, 0x44, 0x0f, // cmp.w r5, r4, lsl #1
                        0x30, 0xbc, // pop {r4, r5}
                        0x11, 0xd2, // bhs the last one: two bytes a pixel or more
                        0x02, 0x9a, // ldr r2, [sp, #8]: x = format
                        0x03, 0x9b, // ldr r3, [sp, #12]: y = type
                        0xdd, 0xf8, 0x14, 0xc0, // ldr ip, [sp, #20]
                        0xcd, 0xf8, 0x00, 0xc0, // str ip, [sp]: width = pixels_size
                        0x4f, 0xf0, 0x01, 0x0c, // mov ip, #1
                        0xcd, 0xf8, 0x04, 0xc0, // str ip, [sp, #4]: height
                        0x41, 0xf6, 0x09, 0x1c, // movw ip, #0x1909
                        0xcd, 0xf8, 0x08, 0xc0, // str ip, [sp, #8]: format
                        0x41, 0xf2, 0x01, 0x4c, // movw ip, #0x1401
                        0xcd, 0xf8, 0x0c, 0xc0, // str ip, [sp, #12]: type
                        0xff, 0xf7, 0x0b, 0xbc, // b.w rcUpdateColorBuffer's encoder
                    ],
                },
                Edit {
                    offset: 0x49c0,
                    old: &[0x2d, 0xe9],
                    new: &[0x70, 0x47], // bx lr
                },
            ],
        },
    ];

    const EGL9_64: &str = "/vendor/lib64/egl/libEGL_emulation.so";
    const EGL9_32: &str = "/vendor/lib/egl/libEGL_emulation.so";

    /// Android 9's EGL library forgets a window surface that is destroyed
    /// while it is current: before it destroys one that waits for that, it
    /// asks whether the variable is a surface, not what it holds
    /// (`s_destroyPendingSurfaceAndSetNull`). Turning the screen off does this
    /// once, and each time kept a window of the screen's size, about 11 MB of
    /// GPU memory. The argument is loaded from the variable here. ROMs built
    /// later have it in the source (`guest/patches/device_goldfish/
    /// pendingsurface.py`).
    const EGL9_PATCHES: &[Patch] = &[
        Patch {
            guest: EGL9_64,
            name: "libEGL_emulation64.so",
            edits: &[
                // The bl after each keeps other builds out.
                Edit {
                    offset: 0x10894, // eglReleaseThread
                    old: &[0xe1, 0x03, 0x17, 0xaa, 0x9c, 0xea, 0xff, 0x97],
                    new: &[0xe1, 0x02, 0x40, 0xf9], // ldr x1, [x23]
                },
                Edit {
                    offset: 0x108d4,
                    old: &[0xe1, 0x03, 0x16, 0xaa, 0x8c, 0xea, 0xff, 0x97],
                    new: &[0xc1, 0x02, 0x40, 0xf9], // ldr x1, [x22]
                },
                Edit {
                    offset: 0x11ff4, // eglMakeCurrent
                    old: &[0xe1, 0x03, 0x1c, 0xaa, 0xc4, 0xe4, 0xff, 0x97],
                    new: &[0x81, 0x03, 0x40, 0xf9], // ldr x1, [x28]
                },
                Edit {
                    offset: 0x12038,
                    old: &[0xe1, 0x03, 0x1b, 0xaa, 0xb3, 0xe4, 0xff, 0x97],
                    new: &[0x61, 0x03, 0x40, 0xf9], // ldr x1, [x27]
                },
            ],
        },
        // The ROM of 2026-12-31.
        Patch {
            guest: EGL9_32,
            name: "libEGL_emulation32.so",
            edits: &[Edit {
                offset: 0x12d36,
                old: &[0x21, 0x46, 0x78, 0x44, 0x0b, 0xf0, 0xcf, 0xf9],
                new: &[0x21, 0x68], // ldr r1, [r4]
            }],
        },
        // Those before.
        Patch {
            guest: EGL9_32,
            name: "libEGL_emulation32.so",
            edits: &[Edit {
                offset: 0x12d2e,
                old: &[0x21, 0x46, 0x78, 0x44, 0x0b, 0xf0, 0xcf, 0xf9],
                new: &[0x21, 0x68], // ldr r1, [r4]
            }],
        },
    ];

    const GNSS: &str = "/vendor/bin/hw/android.hardware.gnss@2.0-service.ranchu";

    /// Android 11 to 13's emulator GPS lists the satellites of each fix
    /// without saying that it uses them: apps that look at the satellites
    /// saw a fix made of none. Here each has all four flags (with ephemeris
    /// and almanac, used, frequency known). ROMs built later have it in the
    /// source (`guest/patches/device_goldfish/satellites.py`).
    const GNSS_PATCHES: &[Patch] = &[
        Patch {
            guest: GNSS,
            name: "gnss11",
            edits: &[Edit {
                offset: 0x8c7c,
                old: &[0x0b, 0x01, 0x80, 0x52, 0xac, 0x83, 0x5e, 0xf8],
                new: &[0xeb, 0x01, 0x80, 0x52], // mov w11, #15
            }],
        },
        Patch {
            guest: GNSS,
            name: "gnss12",
            edits: &[Edit {
                offset: 0x9498,
                old: &[0x0b, 0x01, 0x80, 0x52, 0xac, 0x83, 0x5e, 0xf8],
                new: &[0xeb, 0x01, 0x80, 0x52], // mov w11, #15
            }],
        },
        Patch {
            guest: GNSS,
            name: "gnss13",
            edits: &[Edit {
                offset: 0x9490,
                old: &[0x0b, 0x01, 0x80, 0x52, 0xac, 0x83, 0x5e, 0xf8],
                new: &[0xeb, 0x01, 0x80, 0x52], // mov w11, #15
            }],
        },
    ];

    /// Writes the patched copy of each binary whose bytes are the expected
    /// ones to `<dir>/patched` and returns the bindings for them. A binary
    /// for which that holds for none of its patches (another build of the
    /// image) is left alone.
    fn patched_binaries(dir: &Path, patches: &[Patch]) -> Res<Vec<(String, PathBuf)>> {
        let out = dir.join("patched");
        let mut bound = Vec::new();
        for (i, p) in patches.iter().enumerate() {
            let done = |b: &(String, PathBuf)| b.0 == p.guest;
            if bound.iter().any(done) {
                continue;
            }
            let src = guest_to_host(&dir.join("root"), p.guest.as_bytes());
            let Ok(mut data) = fs::read(&src) else {
                continue;
            };
            let expected = |e: &Edit| data.get(e.offset..e.offset + e.old.len()) == Some(e.old);
            if !p.edits.iter().all(expected) {
                if !patches[i + 1..].iter().any(|q| q.guest == p.guest) {
                    eprintln!("nb-run: {} is not an expected build; not patched", p.guest);
                }
                continue;
            }
            for e in p.edits {
                data[e.offset..e.offset + e.new.len()].copy_from_slice(e.new);
            }
            ctx(fs::create_dir_all(&out), "create", &out)?;
            let dst = out.join(p.name);
            if fs::read(&dst).ok().as_deref() != Some(&data[..]) {
                ctx(fs::write(&dst, &data), "write", &dst)?;
                // It may be a program.
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::Permissions::from_mode(0o755);
                ctx(fs::set_permissions(&dst, mode), "chmod", &dst)?;
            }
            bound.push((p.guest.to_string(), dst));
        }
        Ok(bound)
    }

    fn short(p: &mut ShortPath, v: &[u8], what: &str) -> Res<()> {
        if p.set(v) {
            Ok(())
        } else {
            Err(format!("{what} path is too long ({} bytes)", v.len()))
        }
    }

    /// `--sensors`' list as `nb_abi::devipc::sensors` kinds.
    fn parse_sensors(v: &str) -> Option<u32> {
        use nb_abi::devipc::sensors as s;
        v.split(',')
            .filter(|w| !w.is_empty())
            .try_fold(0u32, |m, w| match w {
                "accel" => Some(m | 1 << s::ACCEL),
                "gyro" => Some(m | 1 << s::GYRO),
                "mag" => Some(m | 1 << s::MAG),
                _ => None,
            })
    }

    pub fn run(args: &[String]) -> Res<()> {
        let dir = ctx(fs::canonicalize(&args[0]), "resolve", Path::new(&args[0]))?;
        let sep = args
            .iter()
            .position(|a| a == "--")
            .ok_or("missing -- before the guest program")?;
        let (mut uid, mut trace, mut boot, mut trace_binder) = (0u32, false, false, false);
        let mut gpu = false;
        let mut gles3 = false;
        let mut su = false;
        let mut translate32 = false;
        let mut block_ads = false;
        let mut sensors = 0u32;
        let mut gps: Option<nb_supervisor::gps::Fix> = None;
        let mut gps_host = false;
        let mut display = None;
        let mut i = 1;
        while i < sep {
            match args[i].as_str() {
                "--uid" => {
                    i += 1;
                    uid = args
                        .get(i)
                        .and_then(|v| v.parse().ok())
                        .ok_or("--uid needs a number")?;
                }
                "--trace" => trace = true,
                "--trace-binder" => trace_binder = true,
                // The guest renders through the host's GPU: its GL calls go
                // to the renderer in the app. Without it the guest renders
                // in software into the framebuffer device.
                "--gpu" => gpu = true,
                "--gles3" => gles3 = true,
                // Apps in the guest may use su (card R7): the ROM's su
                // reads ro.boot.nestbox.su.
                "--su" => su = true,
                // 32-bit guest programs run under nb-a32 (card Y1,
                // arm32-translation.md section 3.8): phones without AArch32,
                // or forced for testing.
                "--translate32" => translate32 = true,
                // Lookups of ad servers fail at once (the virtual phone's
                // "Block ad servers" setting, network.md section 3.1).
                "--block-ads" => block_ads = true,
                // The phone's motion sensors that the app delivers on
                // run/sensors (card D5, sensors.md): a comma list of
                // accel, gyro, mag. Without it the guest has none.
                "--sensors" => {
                    i += 1;
                    let v = args.get(i).map(String::as_str).unwrap_or("");
                    sensors = parse_sensors(v)
                        .ok_or_else(|| format!("--sensors needs accel,gyro,mag (got {v:?})"))?;
                }
                // A simulated GPS position for the guest's GNSS HAL
                // (gps.md): latitude, longitude in degrees and altitude in
                // metres, e.g. 39.9042,116.4074,43.5. Without it the guest's
                // qemud:gps pipe is held open and never answered.
                "--gps" => {
                    i += 1;
                    let v = args.get(i).map(String::as_str).unwrap_or("");
                    gps = Some(
                        nb_supervisor::gps::Fix::parse(v)
                            .ok_or_else(|| format!("--gps needs LAT,LNG,ALT (got {v:?})"))?,
                    );
                }
                // The phone's location for the guest's GNSS HAL (gps.md):
                // the app sends it on run/gps. Until it sends one the
                // qemud:gps pipe is held open without sentences.
                "--gps-host" => gps_host = true,
                // Start a fresh guest: reset what a reboot would reset.
                // Without it the command joins whatever is already running.
                "--boot" => boot = true,
                // The guest's screen, WxH@DPI (card K8). Only with --boot:
                // a command that joins a running guest uses its mode.
                "--display" => {
                    i += 1;
                    let v = args.get(i).map(String::as_str).unwrap_or("");
                    display = Some(Display::parse(v).ok_or_else(|| {
                        format!(
                            "--display needs WxH@DPI, even sides {}..{}, {}..{} dpi (got {v:?})",
                            Display::MIN_SIDE,
                            Display::MAX_SIDE,
                            Display::MIN_DPI,
                            Display::MAX_DPI
                        )
                    })?);
                }
                other => return Err(format!("unknown option {other}")),
            }
            i += 1;
        }
        let guest_args = &args[sep + 1..];
        if guest_args.is_empty() {
            return Err("missing guest program".into());
        }
        // What the ROM says about the guest (card E0). A command that joins
        // a running guest takes su from the running boot's command line.
        let rom = container_rom(&dir)?;
        // Init's second stage, as callers ask for it (`/init
        // --second-stage`, Android 8 and 9), is `/system/bin/init
        // second_stage` from Android 10 on, where /init is only the first
        // stage (card E11).
        let second_stage: Vec<String>;
        let guest_args = if rom.android_api >= 29 && guest_args == ["/init", "--second-stage"] {
            second_stage = vec!["/system/bin/init".into(), "second_stage".into()];
            &second_stage[..]
        } else {
            guest_args
        };
        // The guest starts while its app is on the screen, whose memory
        // Android protects most. A guest program that takes too much must
        // not outlive the rest of the phone's apps, so the guest keeps the
        // score of an app in the background with a notification, as it has
        // when started from there. Lowering the protection is allowed.
        const GUEST_OOM_SCORE: i32 = 200; // PERCEPTIBLE_APP_ADJ
        let score = "/proc/self/oom_score_adj";
        let now = fs::read_to_string(score).ok();
        if now.is_some_and(|s| s.trim().parse::<i32>().is_ok_and(|n| n < GUEST_OOM_SCORE))
            && let Err(e) = fs::write(score, GUEST_OOM_SCORE.to_string())
        {
            eprintln!("nb-run: {score}: {e}");
        }
        if boot {
            // The ROM's precompiled code, which the phone's ART Service may
            // have deleted (repair_precompiled). The guest may still boot
            // without it (its apps run slower), so a failure only warns.
            match repair_precompiled(&dir) {
                Ok(0) => {}
                Ok(n) => eprintln!("nb-run: restored {n} precompiled files"),
                Err(e) => eprintln!("nb-run: precompiled files not checked: {e}"),
            }
        }
        if !boot && let Ok(c) = fs::read_to_string(dir.join("cmdline")) {
            su = c
                .split_whitespace()
                .any(|w| w == "androidboot.nestbox.su=1");
        }
        let mut prof = rom.boot(nb_supervisor::profile::Options {
            gpu,
            gles3,
            su,
            trace,
        })?;
        let goldfish = prof.bits & PROFILE_GOLDFISH != 0;
        // An image without the OMX codecs it lists (vintf.rs): Codec2 has
        // them all, which the ROM's boot properties turn off, and an
        // encoder's input surface is made in its own process (-1). Android
        // 14's image has none and lists none.
        let vintf_files = nb_supervisor::vintf::without_missing_omx(&dir.join("root"));
        if !vintf_files.is_empty() || rom.android_api >= 34 {
            for (k, v) in [
                ("debug.stagefright.ccodec", "4"),
                ("debug.stagefright.c2inputsurface", "-1"),
            ] {
                prof.props.retain(|(o, _)| o != k);
                prof.props.push((k.into(), v.into()));
            }
        }
        // The running guest's mode is kept next to init.pid, for commands
        // that join it.
        let display_file = dir.join("display");
        let display = if boot {
            let d = display.unwrap_or(Display::DEFAULT);
            let text = format!("{}x{}@{}\n", d.width, d.height, d.dpi);
            ctx(fs::write(&display_file, text), "write", &display_file)?;
            write_default_prop(&dir, &d, &prof.props, rom.android_api)?;
            write_vendor_build_prop(&dir, &d, &prof.props, rom.android_api >= 31)?;
            d
        } else {
            if display.is_some() {
                return Err("--display is only for --boot".into());
            }
            fs::read_to_string(&display_file)
                .ok()
                .and_then(|s| Display::parse(s.trim()))
                .unwrap_or(Display::DEFAULT)
        };
        // Android 5's SD card (voldproto): the supervisor answers vold's
        // clients, and the card is the container's /data/media/0, where
        // later versions keep their emulated storage too.
        let sdcard = (prof.bits & PROFILE_VOLD_STUB != 0).then(|| dir.join("root/data/media/0"));
        if let Some(s) = &sdcard {
            ctx(fs::create_dir_all(s), "create", s)?;
            // A /data without a layout version is a single-user one to
            // Android 5's installd, which then moves all of /data/media into
            // /data/media/0 on the first boot: the card (and the shared
            // folder's link in it) ended up in /data/media/0/0. Version 1 is
            // the multi-user layout; installd still makes the later steps'
            // directories.
            let version = dir.join("root/data/.layout_version");
            if !version.exists() {
                ctx(fs::write(&version, "1"), "write", &version)?;
            }
        }
        if boot {
            // Returns in the child only; the parent stays as supervisor.
            nb_supervisor::broker::supervise(
                &dir,
                trace_binder,
                gpu,
                display,
                prof.bits & PROFILE_HWBINDER != 0,
                rom.compat(),
                sdcard.as_deref(),
                block_ads,
                sensors,
                // Google's images up to 7.1 have the emulator's first HAL,
                // without a gyroscope; Android 8's and Nestbox's number
                // the gyroscope in.
                if goldfish && rom.android_api < 26 {
                    nb_supervisor::sensors::Layout::Old
                } else {
                    nb_supervisor::sensors::Layout::Gyro
                },
                if gps_host {
                    Some(nb_supervisor::gps::Gps {
                        source: nb_supervisor::gps::Source::Host(nb_supervisor::gps::Host::new()),
                        api: rom.android_api,
                    })
                } else {
                    gps.map(|fix| nb_supervisor::gps::Gps {
                        source: nb_supervisor::gps::Source::Fixed(fix),
                        api: rom.android_api,
                    })
                },
            )?;
            // Syscall statistics of this boot (card R4): every guest
            // process maps the file and adds to it.
            let stats = dir.join("run").join(nb_abi::STATS_FILE);
            let mut page = vec![0u8; nb_abi::STATS_SIZE];
            page[..4].copy_from_slice(&nb_abi::STATS_MAGIC.to_le_bytes());
            page[4..8].copy_from_slice(&nb_abi::STATS_VERSION.to_le_bytes());
            ctx(fs::write(&stats, page), "write", &stats)?;
        }

        // The loaders live next to this program in nativeLibraryDir. In shell
        // test mode they are plain files in the same directory.
        let me = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let native = std::env::var_os("NB_NATIVE_DIR")
            .map(PathBuf::from)
            .unwrap_or(me.parent().unwrap().into());
        let pick = |names: &[&str]| names.iter().map(|n| native.join(n)).find(|p| p.exists());
        let loader64 = pick(&["libnb_loader.so", "nb-loader"]).ok_or("64-bit loader not found")?;
        let loader32 = pick(&["libnb_loader_32.so", "nb-loader_32"]);
        let a32 = pick(&["libnb_a32.so", "nb-a32"]);
        // Translation is the boot's choice; a command that joins the running
        // guest follows it (the marker the boot leaves).
        let marker = dir.join("translate32");
        if boot {
            if translate32 {
                ctx(fs::write(&marker, b"1\n"), "write", &marker)?;
            } else {
                let _ = fs::remove_file(&marker);
            }
        } else {
            translate32 = marker.exists();
        }
        if translate32 && a32.is_none() {
            return Err("--translate32: nb-a32 is not installed".into());
        }

        // SAFETY: ProcState is plain data; all-zero is a valid value.
        let mut st: Box<ProcState> = unsafe { Box::new_zeroed().assume_init() };
        st.magic = STATE_MAGIC;
        st.version = STATE_VERSION;
        st.used_len = std::mem::size_of::<ProcState>() as u32;
        short(
            &mut st.root,
            dir.join("root").as_os_str().as_bytes(),
            "root",
        )?;
        short(
            &mut st.links,
            dir.join("links").as_os_str().as_bytes(),
            "links",
        )?;
        short(
            &mut st.sock_dir,
            dir.join("run").as_os_str().as_bytes(),
            "run",
        )?;
        short(&mut st.loader64, loader64.as_os_str().as_bytes(), "loader")?;
        if let Some(l) = &loader32 {
            short(&mut st.loader32, l.as_os_str().as_bytes(), "loader")?;
        }
        if let Some(a) = &a32 {
            short(&mut st.a32, a.as_os_str().as_bytes(), "nb-a32")?;
        }
        st.translate32 = translate32 as u32;
        st.profile = prof.bits;
        st.display = display;
        // The kernel a Treble image asks for (card E9): its release for
        // uname, its configuration as /proc/config.gz (bound below).
        let kconfig = dir.join("kernel-config");
        if let Some(k) = nb_supervisor::vintf::for_image(&dir.join("root")) {
            let r = k.release.as_bytes();
            st.kernel_release[..r.len().min(63)].copy_from_slice(&r[..r.len().min(63)]);
            if boot || !kconfig.exists() {
                ctx(fs::write(&kconfig, &k.config), "write", &kconfig)?;
            }
        } else {
            let _ = fs::remove_file(&kconfig);
        }
        for (i, b) in HOST_BINDINGS.iter().enumerate() {
            st.bindings[i].guest.set(b.as_bytes());
            st.bindings[i].host.set(b.as_bytes());
        }
        let mut n = HOST_BINDINGS.len();
        // Guest kernel log goes to a file (the shim opens it in append mode).
        // The host's selinuxfs is hidden behind an empty directory so the
        // guest sees a permissive fake instead (files below, plus the shim's
        // transaction files).
        let kmsg = dir.join("log").join("kmsg.log");
        let selinuxfs = dir.join("selinuxfs");
        ctx(
            fs::create_dir_all(dir.join("log")),
            "create",
            &dir.join("log"),
        )?;
        ctx(fs::create_dir_all(&selinuxfs), "create", &selinuxfs)?;
        let _ = fs::OpenOptions::new().create(true).append(true).open(&kmsg);
        // Plain files of the fake selinuxfs: permissive, and with no class
        // definitions, so every access check is "unknown class, allowed".
        // The transaction files are emulated by the shim.
        // Written only when they differ: a command run in a booted guest
        // (`nb.py guest run`) comes through here too, and a rewrite empties
        // the file for a moment. The status page is mapped by every guest
        // process that checks access (Android 11's servicemanager); one
        // that read it then died of SIGBUS (card E11).
        let status = [0u8; 4096];
        for (name, value) in [
            ("enforce", &b"0"[..]),
            ("policyvers", b"30"),
            ("mls", b"1"),
            ("deny_unknown", b"0"),
            ("reject_unknown", b"0"),
            ("checkreqprot", b"0"),
            ("status", &status[..]),
        ] {
            let p = selinuxfs.join(name);
            if fs::read(&p).ok().as_deref() != Some(value) {
                ctx(fs::write(&p, value), "write", &p)?;
            }
        }
        ctx(
            fs::create_dir_all(selinuxfs.join("class")),
            "create",
            &selinuxfs.join("class"),
        )?;
        // Android 5 needs the classes defined (profile::Rom::selinux_classes).
        if let Some(table) = rom
            .selinux_classes()
            .filter(|_| boot || !selinuxfs.join("class/file").exists())
        {
            let classes = table
                .lines()
                .filter(|l| !l.is_empty() && !l.starts_with('#'));
            for (i, line) in classes.enumerate() {
                let mut words = line.split(' ');
                let Some(name) = words.next() else { continue };
                let c = selinuxfs.join("class").join(name);
                let perms = c.join("perms");
                ctx(fs::create_dir_all(&perms), "create", &perms)?;
                ctx(
                    fs::write(c.join("index"), (i + 1).to_string()),
                    "write",
                    &c.join("index"),
                )?;
                for (j, p) in words.enumerate() {
                    ctx(
                        fs::write(perms.join(p), (j + 1).to_string()),
                        "write",
                        &perms.join(p),
                    )?;
                }
            }
        }
        // What a boot loader would pass on the kernel command line, from
        // the ROM's boot properties and the boot's options (card E0,
        // nb_supervisor::profile). Written at boot only: a command that
        // joins a running guest must not change it (it did, dropping the
        // boot's flags); it took the running guest's root setting above.
        let cmdline = dir.join("cmdline");
        if boot || !cmdline.exists() {
            ctx(fs::write(&cmdline, &prof.cmdline), "write", &cmdline)?;
        }
        if boot {
            let _ = fs::remove_dir_all(dir.join("procsys"));
            // The last run's process groups (the shim's cgroup.rs): cgroups
            // are empty after a boot.
            for place in ["root", "root/acct"] {
                for e in fs::read_dir(dir.join(place))
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    let name = e.file_name();
                    let uid = name.to_str().and_then(|n| n.strip_prefix("uid_"));
                    if uid.is_some_and(|u| u.parse::<u32>().is_ok()) {
                        let _ = fs::remove_dir_all(e.path());
                    }
                }
            }
        }
        // Init opens these for reading before it writes them.
        let vm = dir.join("procsys").join("vm");
        ctx(fs::create_dir_all(&vm), "create", &vm)?;
        for (name, value) in [
            (
                "mmap_rnd_bits",
                "24
",
            ),
            (
                "mmap_rnd_compat_bits",
                "16
",
            ),
        ] {
            put(boot, &vm.join(name), value)?;
        }
        // Android 9's init writes the highest value it can and reads it
        // back; one it cannot read is a security failure (it reboots).
        let kernel = dir.join("procsys").join("kernel");
        ctx(fs::create_dir_all(&kernel), "create", &kernel)?;
        let kptr = kernel.join("kptr_restrict");
        if !kptr.exists() {
            ctx(fs::write(&kptr, "2\n"), "write", &kptr)?;
        }
        // SAFETY: getpid has no preconditions. exec keeps the pid, so this is
        // the pid of the container's first process.
        let init_pid_file = dir.join("init.pid");
        st.init_pid = if boot {
            let pid = unsafe { libc::getpid() };
            ctx(
                fs::write(&init_pid_file, pid.to_string()),
                "write",
                &init_pid_file,
            )?;
            pid
        } else {
            fs::read_to_string(&init_pid_file)
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0)
        };
        // The image's fstab waits for emulator block devices. Replace it with
        // one harmless entry: an empty fstab counts as an error, and init only
        // continues to the later boot stages after a successful mount_all.
        let fstab = dir.join("fstab");
        put(
            boot,
            &fstab,
            "tmpfs /mnt/nbox tmpfs defaults defaults
",
        )?;
        // The guest's view of mounts and filesystems (static until the
        // virtual mount table of card C4 exists).
        let mounts = dir.join("mounts");
        // Android 11 and later: installd looks here for the shared storage in
        // which it deletes the files of an app that is uninstalled.
        let shared = if rom.android_api >= 30 {
            "/dev/block/vdc /mnt/pass_through/0/emulated ext4 rw,seclabel,nosuid,nodev,noatime,data=ordered 0 0\n"
        } else {
            ""
        };
        let table = "rootfs / rootfs ro,seclabel 0 0\n\
                 tmpfs /dev tmpfs rw,seclabel,nosuid,relatime,mode=755 0 0\n\
                 devpts /dev/pts devpts rw,seclabel,relatime,mode=600 0 0\n\
                 proc /proc proc rw,relatime 0 0\n\
                 sysfs /sys sysfs rw,seclabel,relatime 0 0\n\
                 /dev/block/vda /system ext4 ro,seclabel,relatime,data=ordered 0 0\n\
                 /dev/block/vdb /cache ext4 rw,seclabel,nosuid,nodev,noatime,data=ordered 0 0\n\
                 /dev/block/vdc /data ext4 rw,seclabel,nosuid,nodev,noatime,data=ordered 0 0\n";
        put(boot, &mounts, format!("{table}{shared}"))?;
        let filesystems = dir.join("filesystems");
        put(
            boot,
            &filesystems,
            "nodev\tsysfs\nnodev\trootfs\nnodev\ttmpfs\nnodev\tproc\nnodev\tdevpts\n\
                 \text4\n\tvfat\nnodev\tselinuxfs\nnodev\tfuse\nnodev\tsdcardfs\n",
        )?;
        // The kernel's wakeup sources, which BatteryStats reads: one with some
        // time. Without the file, or with only zero times, system_server
        // reports a "terrible failure", which kills it this early in its
        // start (Log.wtf before the activity manager is registered).
        let wakeup = dir.join("wakeup_sources");
        put(
            boot,
            &wakeup,
            concat!(
                "name\t\tactive_count\tevent_count\twakeup_count\texpire_count\t",
                "active_since\ttotal_time\tmax_time\tlast_change\tprevent_suspend_time\n",
                "nestbox\t\t1\t1\t0\t0\t0\t1\t1\t1\t0\n",
            ),
        )?;
        let disabled = dir.join("disabled");
        let devtree = dir.join("devicetree");
        ctx(fs::create_dir_all(&devtree), "create", &devtree)?;
        // The old in-kernel low memory killer's parameters, as files lmkd
        // can write. Android 9's lmkd exits without them or memory pressure
        // events, and it is a critical service (init reboots). It kills
        // nothing this way.
        let lmk = dir.join("lowmemorykiller");
        ctx(fs::create_dir_all(&lmk), "create", &lmk)?;
        for (name, value) in [
            (
                "minfree",
                "18432,23040,27648,32256,55296,80640
",
            ),
            (
                "adj",
                "0,100,200,250,900,950
",
            ),
        ] {
            if !lmk.join(name).exists() {
                ctx(fs::write(lmk.join(name), value), "write", &lmk.join(name))?;
            }
        }
        // The guest's battery and charger (container-layout.md section 2.3):
        // healthd reads them like the kernel's power supply class and polls
        // them every minute. The app keeps them at the phone's own values
        // (BatterySync); a guest started without it has a full battery on
        // mains power.
        let power = dir.join("power_supply");
        for (name, files) in POWER_SUPPLY_DEFAULTS {
            let d = power.join(name);
            ctx(fs::create_dir_all(&d), "create", &d)?;
            for (file, value) in *files {
                if !d.join(file).exists() {
                    ctx(fs::write(d.join(file), value), "write", &d.join(file))?;
                }
            }
        }
        // The guest's network interfaces (network.md section 10), as the
        // shim's ioctls and the supervisor's route netlink show them:
        // Android 5's Java lists /sys/class/net and reads IPv6 addresses
        // from /proc/net/if_inet6, both of which the phone refuses an app.
        let sysnet = dir.join("sysnet");
        for i in &nb_abi::netif::IFACES {
            let d = sysnet.join(std::str::from_utf8(i.name).unwrap_or("?"));
            ctx(fs::create_dir_all(&d), "create", &d)?;
            let mac = i
                .hwaddr
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(":");
            for (file, value) in [
                ("ifindex", i.index.to_string()),
                ("address", mac),
                ("mtu", i.mtu.to_string()),
                ("flags", format!("{:#x}", i.flags & 0xffff)),
                ("type", i.arp_type.to_string()),
                ("operstate", "up".to_string()),
                ("carrier", "1".to_string()),
            ] {
                put(boot, &d.join(file), format!("{value}\n"))?;
            }
            // `eth0/nestbox`, the phone's network, is the app's (NetworkSync).
        }
        let if_inet6 = dir.join("if_inet6");
        put(
            boot,
            &if_inet6,
            "00000000000000000000000000000001 01 80 10 80       lo\n",
        )?;
        let hw = &prof.hardware;
        let idle_adbd = dir.join("adbd");
        put(
            boot,
            &idle_adbd,
            "#!/system/bin/sh\nwhile sleep 86400; do :; done\n",
        )?;
        ctx(
            fs::set_permissions(&idle_adbd, fs::Permissions::from_mode(0o755)),
            "chmod",
            &idle_adbd,
        )?;
        let mut bound: Vec<(String, PathBuf)> = vec![
            ("/sys/class/power_supply".into(), power.clone()),
            ("/sys/class/net".into(), sysnet.clone()),
            ("/proc/net/if_inet6".into(), if_inet6.clone()),
            ("/d/wakeup_sources".into(), wakeup.clone()),
            ("/sys/kernel/debug/wakeup_sources".into(), wakeup.clone()),
            // The guest's adbd would listen on TCP 5555 of the phone and hand a
            // guest root shell to anyone on the network. Hide the binary so
            // the service cannot start.
            ("/sbin/adbd".into(), disabled.clone()),
            // Android 9 and later keep it here (card E9).
            ("/system/bin/adbd".into(), disabled.clone()),
            // Android 11 and later: in its APEX module, which `nb.py rootfs
            // fetch` unpacks to /apex (card E11). Missed at first: Android
            // 11's guest adbd listened on TCP 5555 of every interface. It is
            // not hidden but replaced by a program that does nothing:
            // system_server starts adbd itself when USB debugging is turned
            // on, which SdkSetup does at a new guest's first boot, and
            // crashes if there is nothing to start.
            ("/apex/com.android.adbd/bin/adbd".into(), idle_adbd.clone()),
        ];
        if matches!(rom.android_api, 24 | 25) {
            // Cameras and phones on a USB port, which the guest has not.
            // Android 7's version has vold mount a FUSE for it as soon as
            // the Files app asks for its folders, and crashes when it gets
            // none: every file picker came with "MTP has stopped".
            bound.push((
                "/system/priv-app/MtpDocumentsProvider".into(),
                disabled.clone(),
            ));
        }
        if matches!(rom.android_api, 23..=28) {
            // The kernel's traffic counters, which the phone's no longer has
            // (Android 10 needs none). Without them system_server leaves its
            // network policy service half set up: on Android 9 every boot
            // waits 30 s for the rest, and installing an app that opens web
            // links crashes it (network.md section 5.1). No traffic is
            // counted; nothing reads back what goes into ctrl.
            let counters = dir.join("xt_qtaguid");
            ctx(fs::create_dir_all(&counters), "create", &counters)?;
            for (name, text) in crate::TRAFFIC_COUNTERS {
                put(boot, &counters.join(name), text)?;
            }
            bound.push(("/proc/net/xt_qtaguid".into(), counters));
        }
        // USB debugging is off. The images are test builds, whose init turns
        // it on whatever the properties say, and some apps do not run with
        // it; there is no adbd to use it (above), which Android 12's
        // system_server looked for every second. Before the Android services
        // read the property, and after init has read /data's.
        for rc in ["/init.usb.rc", "/system/etc/init/hw/init.usb.rc"] {
            if let Ok(mut text) = fs::read(dir.join("root").join(&rc[1..])) {
                text.extend_from_slice(
                    b"\n# Nestbox\non early-boot\n    setprop persist.sys.usb.config none\n",
                );
                let copy = dir.join("init.usb.rc");
                put(boot, &copy, text)?;
                bound.push((rc.into(), copy));
            }
        }
        if rom.android_api == 28 && goldfish {
            bound.extend(patched_binaries(&dir, EGL9_PATCHES)?);
        }
        if dir.join("root").join(&GNSS[1..]).exists() {
            bound.extend(patched_binaries(&dir, GNSS_PATCHES)?);
        }
        if rom.android_api >= 21 {
            // The Camera app crashes without a camera, whoever opens it. An
            // app that asks for a photo gets NestboxDisplay's answer.
            for path in [
                "/system/app/Camera2",
                "/system/product/app/Camera2",
                "/product/app/Camera2",
            ] {
                if dir.join("root").join(&path[1..]).exists() {
                    bound.push((path.into(), disabled.clone()));
                }
            }
        }
        if rom.android_api >= 30 {
            // The ROM's files say the phone has cameras and Bluetooth, as the
            // emulator has. The guest has neither, and an app that asks
            // must hear so (Bluetooth on Android 15: below).
            let claims = "/vendor/etc/permissions/android.hardware.bluetooth.xml";
            if dir.join("root").join(&claims[1..]).exists() {
                let missing = dir.join("missing-hardware.xml");
                put(boot, &missing, crate::missing_hardware(rom.android_api))?;
                bound.push((claims.into(), missing));
            }
            // Android 11's bpfloader loads every program in /system/etc/bpf
            // and, when one fails (an app cannot load BPF programs), makes
            // init reboot the guest. With none it only reports them loaded;
            // netd and the rest find no BPF on a device whose first API
            // level is below 28, which the ROM's profile sets (card E11).
            let no_bpf = dir.join("no-bpf");
            ctx(fs::create_dir_all(&no_bpf), "create", &no_bpf)?;
            bound.push(("/system/etc/bpf".into(), no_bpf.clone()));
            // netd attaches its programs (the shim's stand-in, ebpf.rs)
            // to the cgroup v2 root, which it looks up in init's
            // cgroup.rc, and exits when it is not there. Init writes
            // none: no cgroup can be mounted here. This one names the
            // guest's / as that root, not mounted (flags 0, so nothing
            // takes it as usable). Process groups stay where they were
            // without it: an empty root gave /uid_<uid>/pid_<pid> too.
            // Android 11 has no such program, but each process that starts
            // logged some 40 errors without the file.
            // Layout (libprocessgroup cgrouprc_format): file version 1 and a
            // count, then per controller version, flags, name[16] and
            // path[32].
            let mut rc = Vec::with_capacity(64);
            for v in [1u32, 1, 2, 0] {
                rc.extend_from_slice(&v.to_le_bytes());
            }
            let mut name = [0u8; 16];
            name[..7].copy_from_slice(b"cgroup2");
            let mut path = [0u8; 32];
            if rom.android_api >= 34 {
                // Android 14's netd accepts only the usual place. It is a
                // plain folder, new at every boot, that holds the process
                // groups (the shim's cgroup.rs).
                const CGROUP2: &str = "/sys/fs/cgroup";
                path[..CGROUP2.len()].copy_from_slice(CGROUP2.as_bytes());
                let groups = dir.join("cgroup2");
                if boot && groups.exists() {
                    ctx(
                        nb_supervisor::rmtree::remove_tree(&groups),
                        "remove",
                        &groups,
                    )?;
                }
                ctx(fs::create_dir_all(&groups), "create", &groups)?;
                bound.push((CGROUP2.into(), groups));
            } else {
                path[0] = b'/';
            }
            rc.extend_from_slice(&name);
            rc.extend_from_slice(&path);
            let rc_path = dir.join("cgroup.rc");
            put(boot, &rc_path, rc)?;
            bound.push(("/dev/cgroup_info/cgroup.rc".into(), rc_path));
            if rom.android_api >= 31 {
                // Android 12's bpfloader also loads the tethering module's
                // programs and no longer checks for BPF support first.
                bound.push(("/apex/com.android.tethering/etc/bpf".into(), no_bpf.clone()));
                // What bpfloader would have pinned, for the shim's stand-in
                // maps: Android 13's users check each map's sizes.
                let maps = dir.join("run/bpf");
                // At boot only (`put`): Android 13's system_server aborted
                // when it opened a map while a command joined the guest.
                if boot || !maps.exists() {
                    match nb_supervisor::bpfmaps::write_all(&dir.join("root"), &maps) {
                        Ok(n) if trace => eprintln!("nb-run: {n} BPF map records"),
                        Ok(_) => {}
                        Err(e) => eprintln!("nb-run: BPF map records: {e}"),
                    }
                    if rom.android_api >= 34 {
                        label_bpf(&dir, &maps)?;
                    }
                }
                if rom.android_api >= 34 {
                    bound.push(("/sys/fs/bpf".into(), maps));
                }
                // Android 12's emulator image has a real Bluetooth HAL
                // (btlinux), which needs an HCI device an app cannot open:
                // it aborted, and the Bluetooth app with it, in a loop. The
                // guest has no Bluetooth: system_server then starts no
                // Bluetooth stack. The features are also declared in
                // handheld_core_hardware.xml; unavailable-feature removes
                // them wherever they come from.
                if rom.android_api < crate::BLUETOOTH_OFF_API {
                    let no_bt = dir.join("no-bluetooth.xml");
                    put(
                        boot,
                        &no_bt,
                        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<permissions>\n    \
                             <unavailable-feature name=\"android.hardware.bluetooth\" />\n    \
                             <unavailable-feature name=\"android.hardware.bluetooth_le\" />\n\
                             </permissions>\n",
                    )?;
                    for f in [
                        "android.hardware.bluetooth.xml",
                        "android.hardware.bluetooth_le.xml",
                    ] {
                        bound.push((format!("/vendor/etc/permissions/{f}"), no_bt.clone()));
                    }
                } else {
                    // Android 15 lists no sound output at all on a phone
                    // without a Bluetooth adapter (its fallback class answers
                    // with an empty list), and System UI's media card crashed
                    // on that, over and over, while anything played. So the
                    // guest has an adapter, which is off: system_server's
                    // part runs, the Bluetooth app is not there to be
                    // started. Turning it on does nothing.
                    let apps = "apex/com.android.btservices/app";
                    for app in fs::read_dir(dir.join("root").join(apps))
                        .into_iter()
                        .flatten()
                        .flatten()
                    {
                        let name = app.file_name();
                        let path = format!("/{apps}/{}", name.to_string_lossy());
                        bound.push((path, disabled.clone()));
                    }
                }
                if rom.android_api >= 33 {
                    // An app may not change the firewall: every iptables-restore
                    // fails. Android 13's netd then exits (BandwidthController),
                    // and the zygote restarts with it; earlier ones went on.
                    // netd keeps one iptables-restore per IP version, writes
                    // rule batches followed by "#PING" and waits for "#PING" on
                    // its output. This one takes every batch and answers each
                    // ping: a firewall that accepts rules and enforces none,
                    // as Nestbox's other netd stand-ins. A chain listing
                    // (`-L`, netd's tether counters) gets the two header lines
                    // of an empty chain: system_server fails to start when
                    // netd cannot parse them.
                    let ipt = dir.join("iptables-restore");
                    put(
                        boot,
                        &ipt,
                        r##"#!/system/bin/sh
# Nestbox: accepts every rule batch, applies none.
while IFS= read -r line; do
    case "$line" in
    "#PING") echo "#PING" ;;
    *"-L "*)
        chain=${line##*-L }
        chain=${chain%% *}
        echo "Chain $chain (1 references)"
        echo "    pkts      bytes target     prot opt in     out     source               destination"
        ;;
    esac
done
"##,
                    )?;
                    ctx(
                        fs::set_permissions(&ipt, fs::Permissions::from_mode(0o755)),
                        "chmod",
                        &ipt,
                    )?;
                    for b in ["iptables-restore", "ip6tables-restore"] {
                        bound.push((format!("/system/bin/{b}"), ipt.clone()));
                    }
                    // netd sets data alerts and quotas by writing the quota
                    // module's files (/proc/net/xt_quota/globalAlert, one per
                    // interface quota), which an app may not; Android 13's
                    // system_server dies when the global alert fails. They
                    // are plain files here, which nothing reads back.
                    let quota = dir.join("xt_quota");
                    ctx(fs::create_dir_all(&quota), "create", &quota)?;
                    let alert = quota.join("globalAlert");
                    if !alert.exists() {
                        ctx(fs::write(&alert, b"0\n"), "write", &alert)?;
                    }
                    bound.push(("/proc/net/xt_quota".into(), quota));
                }
                if rom.android_api >= 34 {
                    // Android 14's bpfloader starts with a directory in
                    // /sys/fs/bpf even without programs to load, and init
                    // shuts the guest down when it fails. This one only says
                    // that it is done, which netd waits for.
                    let loader = dir.join("bpfloader");
                    put(
                        boot,
                        &loader,
                        "#!/system/bin/sh\nsetprop bpf.progs_loaded 1\n",
                    )?;
                    ctx(
                        fs::set_permissions(&loader, fs::Permissions::from_mode(0o755)),
                        "chmod",
                        &loader,
                    )?;
                    // Android 15's is in the tethering module.
                    bound.push((
                        "/apex/com.android.tethering/bin/netbpfload".into(),
                        loader.clone(),
                    ));
                    bound.push(("/system/bin/bpfloader".into(), loader));
                    // It tries every kernel module of the emulator's.
                    bound.push(("/vendor/bin/dlkm_loader".into(), disabled.clone()));
                }
            }
            // vold aborts FUSE connections it left behind by listing this
            // directory, and dies when it may not (an app may not); there
            // are none to abort.
            bound.push(("/sys/fs/fuse/connections".into(), no_bpf));
            // linkerconfig writes the linker's namespaces (APEX libraries
            // included) to /linkerconfig/bootstrap and /linkerconfig/default,
            // and init binds the one for its mount namespace onto
            // /linkerconfig. The shim binds only onto empty directories, so
            // the binding is made here, to the bootstrap one: it is written
            // first, before init starts services such as lmkd, and with the
            // APEX modules in /apex from the start (`nb.py rootfs fetch`)
            // both are the same. It also holds the configs of the programs
            // in APEX modules (/linkerconfig/<module>/ld.config.txt: statsd).
            // The longest binding wins, so the two directories themselves
            // stay where linkerconfig writes them.
            let lc = dir.join("root/linkerconfig");
            for sub in ["bootstrap", "default"] {
                let d = lc.join(sub);
                ctx(fs::create_dir_all(&d), "create", &d)?;
                bound.push((format!("/linkerconfig/{sub}"), d));
            }
            if prof.bits & nb_abi::PROFILE_APEXD != 0 {
                // Android 14's apexd starts the modules in two steps, and
                // the configuration for the first lacks the others: the
                // shim points this link at the one init binds.
                let current = lc.join("current");
                if boot {
                    let _ = fs::remove_file(&current);
                    ctx(symlink("bootstrap", &current), "symlink", &current)?;
                }
                bound.push(("/linkerconfig".into(), current));
                // Without the queue settings of a loop device apexd does not
                // use it (nb_shim::loopdev has the devices themselves).
                let blocks = dir.join("sys_block");
                let queue = blocks.join("loop0/queue");
                ctx(fs::create_dir_all(&queue), "create", &queue)?;
                let ahead = queue.join("read_ahead_kb");
                if !ahead.exists() {
                    ctx(fs::write(&ahead, "128\n"), "write", &ahead)?;
                }
                for i in 1..128 {
                    let l = blocks.join(format!("loop{i}"));
                    if fs::symlink_metadata(&l).is_err() {
                        ctx(symlink("loop0", &l), "symlink", &l)?;
                    }
                }
                bound.push(("/sys/block".into(), blocks));
            } else {
                bound.push(("/linkerconfig".into(), lc.join("bootstrap")));
            }
            bound.extend(patched_binaries(&dir, PATCHES)?);
        }
        if goldfish {
            // Android 9's emulator network script starts a DHCP client on
            // the emulator's eth0, which the guest does not have (its network
            // is Nestbox's, network.md): init restarted it every 5 s. The
            // script's service is oneshot, so hidden it just fails once.
            bound.push(("/vendor/bin/init.ranchu-net.sh".into(), disabled.clone()));
            // Android 4.4's emulator image lets apps record at 8 or 16 kHz
            // mono only (its audio_policy.conf; its remote-submix module is
            // not in the image): apps asking for anything else were refused
            // (card E4). Nestbox's policy lists the usual rates in mono and
            // stereo; AudioFlinger opens the HAL at its 8 kHz mono and
            // converts.
            if rom.android_api < 21 {
                let conf = dir.join("audio_policy.conf");
                put(boot, &conf, crate::AUDIO_POLICY_4)?;
                bound.push(("/system/etc/audio_policy.conf".into(), conf));
            }
        }
        bound.extend([
            ("/proc/mounts".into(), mounts.clone()),
            ("/proc/self/mounts".into(), mounts.clone()),
            ("/proc/filesystems".into(), filesystems.clone()),
            ("/dev/kmsg".into(), kmsg.clone()),
            ("/sys/fs/selinux".into(), selinuxfs.clone()),
            // Android 9's init opens it as its /dev/null (InitKernelLogging).
            ("/sys/fs/selinux/null".into(), PathBuf::from("/dev/null")),
            // The phone's device tree: Android 9's init turns its
            // firmware/android node into ro.boot properties (the phone's
            // fstab and vbmeta). The guest sees an empty one.
            ("/proc/device-tree".into(), devtree.clone()),
            ("/sys/module/lowmemorykiller/parameters".into(), lmk.clone()),
            ("/sys/firmware/devicetree".into(), devtree.clone()),
            ("/proc/cmdline".into(), cmdline.clone()),
            // The image's default.prop plus the screen density (card K8).
            ("/default.prop".into(), dir.join("default.prop")),
            // Android 9 reads it from here (system-as-root; /default.prop
            // is a link to it). Skipped where the image has none.
            (
                "/system/etc/prop.default".into(),
                if dir.join("root/system/etc/prop.default").exists() {
                    dir.join("default.prop")
                } else {
                    dir.join("root/system/etc/prop.default")
                },
            ),
            // Init reads fstab.<ro.hardware> (card E0: from the ROM).
            (format!("/fstab.{hw}-noencrypt"), fstab.clone()),
            (format!("/fstab.{hw}"), fstab.clone()),
        ]);
        if kconfig.exists() {
            bound.push(("/proc/config.gz".into(), kconfig.clone()));
        }
        if let Some(s) = &sdcard {
            for g in [
                nb_supervisor::voldproto::MOUNT_POINT,
                nb_supervisor::voldproto::VOLD_PATH,
            ] {
                bound.push((g.into(), s.clone()));
            }
        }
        for (guest, text) in &vintf_files {
            // vendor-manifest.xml and compatibility_matrix.N.xml.
            let name = guest.rsplit('/').next().unwrap_or(guest);
            let path = dir.join(name.replace("manifest", "vendor-manifest"));
            if boot || !path.exists() {
                ctx(fs::write(&path, text), "write", &path)?;
            }
            bound.push((format!("/{guest}"), path));
        }
        if dir.join("vendor-build.prop").exists() {
            bound.push(("/vendor/build.prop".into(), dir.join("vendor-build.prop")));
        }
        // Android 9 keeps it in the vendor partition.
        if dir.join(format!("root/vendor/etc/fstab.{hw}")).exists() {
            bound.push((format!("/vendor/etc/fstab.{hw}"), fstab.clone()));
        }
        if goldfish {
            // Without host GPU emulation the image's gralloc falls back to
            // the software one, but looks for it under a name the image
            // does not ship.
            bound.push((
                "/system/lib64/hw/gralloc.goldfish.default.so".into(),
                dir.join("root/system/lib64/hw/gralloc.default.so"),
            ));
            // Sound: the image's primary audio HAL drives an ALSA card; its
            // legacy twin writes PCM to /dev/eac, which the supervisor
            // serves (docs/specs/audio.md).
            bound.push((
                "/system/lib64/hw/audio.primary.goldfish.so".into(),
                dir.join("root/system/lib64/hw/audio.primary.goldfish_legacy.so"),
            ));
            // Android 9 and later: the HALs are in the vendor partition, and
            // the primary one drives the emulator's ALSA card (card E9).
            bound.push((
                "/vendor/lib64/hw/audio.primary.goldfish.so".into(),
                dir.join("root/vendor/lib64/hw/audio.primary.goldfish_legacy.so"),
            ));
        }
        // Android 11 to 13: the HAL drives an ALSA card through tinyalsa,
        // which is Nestbox's own here (audio.md section 2.3). Bound at the
        // one path the HAL loads it from: the linker asks for a file's guest
        // path, and that is the first one the file is bound at.
        if let Some(lib) = pick(&["libnb_tinyalsa.so"]).filter(|_| rom.android_api >= 30) {
            let vndk = format!("com.android.vndk.v{}", rom.android_api);
            let paths = [
                "vendor/lib64/libtinyalsav2.so".to_string(),
                format!("apex/{vndk}/lib64/libtinyalsa.so"),
            ];
            if let Some(g) = paths.iter().find(|g| dir.join("root").join(g).exists()) {
                bound.push((format!("/{g}"), lib));
            }
        }
        for (g, h) in &bound {
            // A substitute from the image itself only where the image has
            // it: Nestbox's own ROM (nbox_arm64, card R2) ships the HALs
            // under the names the guest looks for.
            if h.starts_with(dir.join("root")) && !h.exists() {
                continue;
            }
            if n == st.bindings.len() {
                return Err(format!("too many bindings (at {g})"));
            }
            st.bindings[n].guest.set(g.as_bytes());
            short(
                &mut st.bindings[n].host,
                h.as_os_str().as_bytes(),
                "binding",
            )?;
            n += 1;
        }
        // Root for apps is off unless asked for (card R7): su is then hidden,
        // so apps that look for it do not find it either. The guest's own
        // root (init, nb.py's shell) does not need it.
        if !su && n < st.bindings.len() {
            st.bindings[n].guest.set(b"/system/xbin/su");
            short(
                &mut st.bindings[n].host,
                dir.join("disabled").as_os_str().as_bytes(),
                "binding",
            )?;
            n += 1;
        }
        // The shared folder (card X2): the guest's /sdcard/Shared links to
        // this phone directory. An identity binding makes the shim map the
        // phone path back to itself, so the current directory, relative
        // paths and link targets inside it work for guest programs.
        if let Some(shared) = std::env::var_os("NB_SHARED_DIR") {
            let b = shared.as_bytes();
            if b.first() == Some(&b'/') && n < st.bindings.len() {
                short(&mut st.bindings[n].guest, b, "shared folder")?;
                short(&mut st.bindings[n].host, b, "shared folder")?;
                n += 1;
            }
        }
        st.n_bindings = n as u32;

        if boot {
            // /mnt and /storage are tmpfs on a real device: empty after a
            // reboot. This also drops the mount points of the last run
            // (symlinks ending in "/.", nb_shim::fs::mount).
            for top in ["mnt", "storage"] {
                empty_dir(&dir.join("root").join(top))?;
            }
            // Emulated storage without FUSE: the guest's sdcard daemon
            // mounts sdcardfs when it is told the kernel has it, and the
            // shim turns those mounts into directory bindings.
            let props = dir.join("root/data/property");
            if fs::symlink_metadata(&props).is_err() {
                ctx(fs::create_dir_all(&props), "mkdir", &props)?;
                set_meta(
                    &props,
                    &Meta {
                        mode: 0o700,
                        ..Meta::default()
                    },
                )?;
            }
            let prop = props.join("persist.sys.sdcardfs");
            ctx(fs::write(&prop, "force_on"), "write", &prop)?;
            set_meta(
                &prop,
                &Meta {
                    mode: 0o600,
                    ..Meta::default()
                },
            )?;
        }
        // What the guest's first-stage init or a reboot would have reset.
        let devroot = dir.join("root").join("dev");
        let stale_entries: &[&str] = if boot {
            &["socket", "__properties__", ".booting", "goldfish_pipe"]
        } else {
            &[]
        };
        for stale in stale_entries {
            let p = devroot.join(stale);
            let _ = fs::remove_dir_all(&p);
            let _ = fs::remove_file(&p);
        }
        // /apex is a new tmpfs at every start of a phone: what the last
        // one's apexd mounted there (the shim's links) goes.
        if boot
            && prof.bits & nb_abi::PROFILE_APEXD != 0
            && let Ok(entries) = fs::read_dir(dir.join("root/apex"))
        {
            for e in entries.flatten() {
                let name = e.file_name();
                let name = name.to_string_lossy();
                if name.contains('@') || name.ends_with("apex-info-list.xml") {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        // So that the guest can see the nodes. Opening them is handled by
        // the shim (nb_shim::binder, nb_shim::ashmem), never by these files.
        // "input": the guest's input reader watches it for devices to appear.
        for d in ["socket", "pts", "input"] {
            let p = devroot.join(d);
            if fs::symlink_metadata(&p).is_err() {
                ctx(fs::create_dir_all(&p), "mkdir", &p)?;
                set_meta(
                    &p,
                    &Meta {
                        mode: 0o755,
                        ..Meta::default()
                    },
                )?;
            }
        }
        let legacy_logger = prof.bits & nb_abi::PROFILE_LEGACY_LOGGER != 0;
        let mut dirs = vec!["graphics"];
        // Android 4.4's logcat looks for the buffers before opening them.
        if legacy_logger {
            dirs.push("log");
        }
        for d in dirs {
            let p = devroot.join(d);
            if fs::symlink_metadata(&p).is_ok() {
                continue;
            }
            ctx(fs::create_dir_all(&p), "mkdir", &p)?;
            set_meta(
                &p,
                &Meta {
                    mode: 0o755,
                    ..Meta::default()
                },
            )?;
        }
        for (name, rdev) in [
            ("binder", 10 << 8 | 60),
            // Android 8 and later (card B11).
            ("hwbinder", 10 << 8 | 59),
            ("vndbinder", 10 << 8 | 58),
            ("ashmem", 10 << 8 | 61),
            ("graphics/fb0", 29 << 8),
            ("goldfish_pipe", 10 << 8 | 62),
            ("eac", 10 << 8 | 63),
            // apexd waits for it (Android 14).
            ("loop-control", 10 << 8 | 237),
            ("input/event0", 13 << 8 | 64),
            // Android 4.4's logger (card E4): the shim opens them.
            ("log/main", 10 << 8 | 36),
            ("log/events", 10 << 8 | 37),
            ("log/radio", 10 << 8 | 38),
            ("log/system", 10 << 8 | 39),
        ] {
            // The emulator's devices exist only for its images (card E0).
            if !goldfish && matches!(name, "goldfish_pipe" | "eac") {
                continue;
            }
            if prof.bits & PROFILE_HWBINDER == 0 && matches!(name, "hwbinder" | "vndbinder") {
                continue;
            }
            if !legacy_logger && name.starts_with("log/") {
                continue;
            }
            if prof.bits & nb_abi::PROFILE_APEXD == 0 && name == "loop-control" {
                continue;
            }
            let node = devroot.join(name);
            if fs::symlink_metadata(&node).is_err() {
                ctx(fs::File::create(&node), "create", &node)?;
                set_meta(
                    &node,
                    &Meta {
                        kind: META_KIND_CHR,
                        mode: 0o666,
                        rdev,
                        ..Meta::default()
                    },
                )?;
            }
        }
        let c = &mut st.creds;
        (c.ruid, c.euid, c.suid, c.fsuid) = (uid, uid, uid, uid);
        (c.rgid, c.egid, c.sgid, c.fsgid) = (uid, uid, uid, uid);
        if uid == 0 {
            (c.cap_effective, c.cap_permitted, c.cap_bounding) = (!0, !0, !0);
        }
        st.umask = 0o022;

        // State memfd, inherited by the loader (SP1 section 3).
        // SAFETY: plain syscalls with valid arguments.
        let fd = unsafe { libc::syscall(libc::SYS_memfd_create, c"nb-state".as_ptr(), 0) } as i32;
        if fd < 0 {
            return Err(format!("memfd_create: {}", io::Error::last_os_error()));
        }
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&*st as *const ProcState).cast::<u8>(),
                std::mem::size_of::<ProcState>(),
            )
        };
        // SAFETY: bytes is a valid buffer.
        if unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) } != bytes.len() as isize {
            return Err(format!("write state: {}", io::Error::last_os_error()));
        }

        ctx(
            std::env::set_current_dir(dir.join("root")),
            "chdir",
            &dir.join("root"),
        )?;

        let c = |s: &str| CString::new(s).unwrap();
        // The loader of the program's ELF class (byte 4: 1 = 32-bit). Read
        // through the host's view of the root: a program reached through an
        // absolute guest link falls back to the 64-bit loader.
        let mut head = [0u8; 5];
        let is32 = fs::File::open(dir.join("root").join(guest_args[0].trim_start_matches('/')))
            .and_then(|mut f| f.read_exact(&mut head))
            .is_ok()
            && head[..4] == *b"\x7fELF"
            && head[4] == 1;
        let loader = match (&loader32, is32) {
            (Some(l), true) => l,
            _ => &loader64,
        };
        // A 32-bit program on a translating host runs under nb-a32, which
        // takes the 32-bit loader as its program (arm32-translation.md
        // section 3.6).
        let mut argv = Vec::new();
        if is32 && translate32 {
            argv.push(cpath(a32.as_ref().unwrap()));
        }
        argv.push(cpath(loader));
        argv.push(c(&format!("{fd}:{}", guest_args[0])));
        argv.extend(guest_args.iter().map(|a| c(a)));
        let term = std::env::var("TERM").unwrap_or_else(|_| "xterm".into());
        let env = [
            c(&format!("PATH={}", prof.path)),
            c("ANDROID_ROOT=/system"),
            c("ANDROID_DATA=/data"),
            c("HOME=/data"),
            c("INIT_SECOND_STAGE=true"),
            c(&format!("TERM={term}")),
            // Set by the first stage of Android 9's init, which Nestbox
            // skips; the second stage turns them into properties and
            // crashes without them.
            c(&format!("INIT_STARTED_AT={}", boottime_ns())),
            c("INIT_SELINUX_TOOK=0"),
        ];
        // A command joining a running guest also gets what the ROM's init
        // scripts export (BOOTCLASSPATH, EXTERNAL_STORAGE, ...), as adb's
        // shell would; never in place of Nestbox's own variables.
        let mut joined: Vec<(String, String)> = Vec::new();
        if !boot {
            // The last one is Android 12's and later: derive_classpath
            // writes the class paths there at boot.
            for rc in [
                "init.rc",
                "init.environ.rc",
                "data/system/environ/classpath",
            ] {
                if let Ok(text) = fs::read_to_string(dir.join("root").join(rc)) {
                    for (k, v) in nb_supervisor::profile::init_exports(&text) {
                        joined.retain(|(o, _)| *o != k);
                        joined.push((k, v));
                    }
                }
            }
            let ours = env.iter().map(|e| e.to_bytes()).collect::<Vec<_>>();
            joined.retain(|(k, _)| {
                !ours
                    .iter()
                    .any(|e| e.starts_with(k.as_bytes()) && e.get(k.len()) == Some(&b'='))
                    && !prof.env.iter().any(|(rk, _)| rk == k)
            });
        }
        // The ROM's environment (card E0), after Nestbox's own.
        let rom_env: Vec<CString> = prof
            .env
            .iter()
            .chain(joined.iter())
            .map(|(k, v)| c(&format!("{k}={v}")))
            .collect();
        let mut argv_p: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
        argv_p.push(std::ptr::null());
        let mut env_p: Vec<*const libc::c_char> =
            env.iter().chain(&rom_env).map(|a| a.as_ptr()).collect();
        env_p.push(std::ptr::null());
        // A command joining a uniprocessor guest runs on its CPU (cpupin).
        #[cfg(target_os = "android")]
        if !boot && prof.bits & nb_abi::PROFILE_UNIPROCESSOR != 0 {
            if let Some(cpu) = nb_supervisor::cpupin::guest_cpu(st.init_pid) {
                nb_supervisor::cpupin::pin_self(cpu);
            }
        }
        // Android 4.4's memory layout for its 32-bit programs
        // (PROFILE_LEGACY_MMAP): an unlimited stack at exec selects it, in
        // the kernel and likewise in nb-a32; the loader restores the limit.
        if prof.bits & nb_abi::PROFILE_LEGACY_MMAP != 0 {
            let mut lim = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            // SAFETY: valid rlimit structure.
            unsafe {
                if libc::getrlimit(libc::RLIMIT_STACK, &mut lim) == 0 {
                    lim.rlim_cur = lim.rlim_max;
                    libc::setrlimit(libc::RLIMIT_STACK, &lim);
                }
            }
        }
        // SAFETY: valid NUL-terminated arrays.
        unsafe { libc::execve(argv_p[0], argv_p.as_ptr(), env_p.as_ptr()) };
        Err(format!(
            "exec {}: {}",
            loader.display(),
            io::Error::last_os_error()
        ))
    }

    // Keep `Read` imported for io::copy on tar entries across tar versions.
    #[allow(dead_code)]
    fn _assert_read<T: Read>(_: &T) {}
}

/// From here on the guest has a Bluetooth adapter that stays off.
#[cfg(target_os = "android")]
const BLUETOOTH_OFF_API: u32 = 35;

/// A permissions file for Android 11 and later that takes back the hardware
/// the ROM's other files announce and the guest does not have. Whatever file
/// names a feature, `unavailable-feature` wins.
#[cfg(target_os = "android")]
fn missing_hardware(api: u32) -> String {
    const CAMERA: &[&str] = &[
        "",
        ".any",
        ".ar",
        ".autofocus",
        ".capability.manual_post_processing",
        ".capability.manual_sensor",
        ".capability.raw",
        ".concurrent",
        ".flash",
        ".front",
        ".level.full",
    ];
    let mut names: Vec<String> = CAMERA.iter().map(|c| format!("camera{c}")).collect();
    if api < BLUETOOTH_OFF_API {
        names.extend(["bluetooth".into(), "bluetooth_le".into()]);
    }
    let mut xml = String::from("<permissions>\n");
    for n in names {
        xml += &format!("    <unavailable-feature name=\"android.hardware.{n}\" />\n");
    }
    xml + "</permissions>\n"
}

/// The files of `/proc/net/xt_qtaguid` with nothing counted, as Android's old
/// kernels wrote them (network.md section 5.1).
#[cfg(target_os = "android")]
const TRAFFIC_COUNTERS: [(&str, &str); 4] = [
    ("ctrl", ""),
    ("iface_stat_all", ""),
    (
        "iface_stat_fmt",
        "ifname total_skb_rx_bytes total_skb_rx_packets total_skb_tx_bytes total_skb_tx_packets\n",
    ),
    (
        "stats",
        "idx iface acct_tag_hex uid_tag_int cnt_set rx_bytes rx_packets tx_bytes tx_packets \
         rx_tcp_bytes rx_tcp_packets rx_udp_bytes rx_udp_packets rx_other_bytes rx_other_packets \
         tx_tcp_bytes tx_tcp_packets tx_udp_bytes tx_udp_packets tx_other_bytes tx_other_packets\n",
    ),
];

/// The audio policy for Android 4.4's emulator image (card E4): the image's
/// own output, and a microphone at the usual rates in mono and stereo.
#[cfg(target_os = "android")]
const AUDIO_POLICY_4: &str = "global_configuration {
  attached_output_devices AUDIO_DEVICE_OUT_SPEAKER
  default_output_device AUDIO_DEVICE_OUT_SPEAKER
  attached_input_devices AUDIO_DEVICE_IN_BUILTIN_MIC
}

audio_hw_modules {
  primary {
    outputs {
      primary {
        sampling_rates 44100
        channel_masks AUDIO_CHANNEL_OUT_STEREO
        formats AUDIO_FORMAT_PCM_16_BIT
        devices AUDIO_DEVICE_OUT_SPEAKER
        flags AUDIO_OUTPUT_FLAG_PRIMARY
      }
    }
    inputs {
      primary {
        sampling_rates 8000|11025|16000|22050|32000|44100|48000
        channel_masks AUDIO_CHANNEL_IN_MONO|AUDIO_CHANNEL_IN_STEREO
        formats AUDIO_FORMAT_PCM_16_BIT
        devices AUDIO_DEVICE_IN_BUILTIN_MIC
      }
    }
  }
}
";

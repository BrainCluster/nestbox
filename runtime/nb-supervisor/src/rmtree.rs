//! Deleting a container or ROM folder (cards K4, K5). Pure std code,
//! tested on the build machine.
//!
//! A container's tree holds symlinks to host paths: absolute guest links
//! are stored with the container root in front (paths.md), and
//! `/sdcard/Shared` points at the phone's shared storage. Deleting must
//! remove the links, never what they point to. It must also cope with
//! directories whose real mode lacks write permission (container-layout.md
//! section 4): those are made writable first.

use std::fs;
use std::io;
use std::path::Path;

/// Removes `path` and everything below it without following any symlink.
/// A symlink given as `path` is removed itself.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !meta.is_dir() {
        // A file or a symlink (to a directory or not): unlink the entry.
        return fs::remove_file(path).or_else(|e| {
            // Windows removes a symlink to a directory with remove_dir.
            if meta.file_type().is_symlink() {
                fs::remove_dir(path)
            } else {
                Err(e)
            }
        });
    }
    make_writable(path, &meta)?;
    for entry in fs::read_dir(path)? {
        remove_tree(&entry?.path())?;
    }
    fs::remove_dir(path)
}

#[cfg(unix)]
fn make_writable(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = meta.permissions().mode();
    if mode & 0o700 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o700))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_writable(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    let mut p = meta.permissions();
    if p.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(false);
        fs::set_permissions(path, p)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("nb-rmtree-{name}-{}", std::process::id()));
        let _ = remove_tree(&d);
        d
    }

    #[cfg(unix)]
    fn link_dir(target: &Path, link: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn link_dir(target: &Path, link: &Path) -> io::Result<()> {
        // Needs developer mode or admin rights on Windows; a junction is
        // not the same thing, so skip the test without them.
        std::os::windows::fs::symlink_dir(target, link)
    }

    #[test]
    fn removes_a_tree_but_not_what_links_point_to() {
        let base = scratch("links");
        let outside = base.join("phone-shared");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("photo.jpg"), b"keep me").unwrap();
        let tree = base.join("container");
        fs::create_dir_all(tree.join("root/data/media/0")).unwrap();
        fs::write(tree.join("root/data/file"), b"x").unwrap();
        if link_dir(&outside, &tree.join("root/data/media/0/Shared")).is_err() {
            eprintln!("no symlink rights here; skipped");
            let _ = remove_tree(&base);
            return;
        }
        remove_tree(&tree).unwrap();
        assert!(!tree.exists());
        assert_eq!(fs::read(outside.join("photo.jpg")).unwrap(), b"keep me");
        remove_tree(&base).unwrap();
    }

    #[test]
    fn missing_is_fine_and_read_only_dirs_go() {
        let base = scratch("ro");
        remove_tree(&base).unwrap();
        fs::create_dir_all(base.join("a/b")).unwrap();
        fs::write(base.join("a/b/f"), b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(base.join("a"), fs::Permissions::from_mode(0o500)).unwrap();
        }
        remove_tree(&base).unwrap();
        assert!(!base.exists());
    }
}

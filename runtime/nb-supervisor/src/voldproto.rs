//! Android 5's vold as its clients see it (card E5, container-layout.md
//! section 2.5).
//!
//! The emulator images of Android 5 and older keep their external storage
//! on an SD card: a block device that vold mounts (vfat) and a FUSE daemon
//! serves at `/storage/sdcard`. A container has neither, so the guest's
//! vold finds no volume and MountService reports the storage as unmounted:
//! apps have no external storage. With `PROFILE_VOLD_STUB` the shim sends
//! clients of `/dev/socket/vold` (MountService, `vdc`) to the supervisor,
//! which answers here: one SD card, always mounted. `/storage/sdcard` and
//! vold's own path for it are bound to the container's `/data/media/0`.
//! The guest's vold keeps running, without clients.
//!
//! The protocol is vold's FrameworkListener: a command is a sequence
//! number and arguments, NUL-terminated; every answer line is a code, the
//! sequence number and text, and the last one has a code of 200 or more.

use std::path::{Component, Path, PathBuf};

/// The SD card's label, guest mount point and vold's path for it, as in the
/// emulator image's fstab and init.ranchu.rc.
pub const LABEL: &str = "sdcard";
pub const MOUNT_POINT: &str = "/storage/sdcard";
pub const VOLD_PATH: &str = "/mnt/media_rw/sdcard";

/// vold's response codes (ResponseCode.h).
const VOLUME_LIST_RESULT: u32 = 110;
const COMMAND_OKAY: u32 = 200;
const SHARE_ENABLED_RESULT: u32 = 212;
const PASSWORD_TYPE_RESULT: u32 = 213;
const OPERATION_FAILED: u32 = 400;
const OP_FAILED_STORAGE_NOT_FOUND: u32 = 406;
/// `Volume::State_Mounted`.
const STATE_MOUNTED: u32 = 4;

/// The host directory for a guest path on the SD card (under either of its
/// paths), or None for any other path or one that leaves the card.
pub fn host_path(storage: &Path, guest: &str) -> Option<PathBuf> {
    let rest = [MOUNT_POINT, VOLD_PATH].iter().find_map(|p| {
        guest
            .strip_prefix(p)
            .filter(|r| r.is_empty() || r.starts_with('/'))
    })?;
    let mut out = storage.to_path_buf();
    for c in Path::new(rest).components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

/// The answer lines to one command (without its sequence number).
/// `mkdir` makes a directory and its parents, as `volume mkdirs` asks.
pub fn answer(
    args: &[String],
    storage: &Path,
    mkdir: &dyn Fn(&Path) -> bool,
) -> Vec<(u32, String)> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let ok = |text: &str| vec![(COMMAND_OKAY, text.to_string())];
    match a.as_slice() {
        ["volume", "list", ..] => vec![
            (
                VOLUME_LIST_RESULT,
                format!("{LABEL} {MOUNT_POINT} {STATE_MOUNTED}"),
            ),
            (COMMAND_OKAY, "Volumes listed.".into()),
        ],
        // An app's own directories (Context.getExternalFilesDir and the
        // like); MountService has checked that they are the caller's.
        ["volume", "mkdirs", path] => match host_path(storage, path) {
            Some(p) if mkdir(&p) => ok("volume operation succeeded"),
            _ => vec![(OPERATION_FAILED, "Failed to create directories".into())],
        },
        // USB mass storage: never available.
        ["volume", "shared", ..] => vec![(SHARE_ENABLED_RESULT, "ums disabled".into())],
        // Mount, unmount, format, share: the card stays as it is.
        ["volume", ..] => ok("volume operation succeeded"),
        // Nothing holds files open on the card as far as vold knows.
        ["storage", "users", ..] => ok("Storage user list complete"),
        // No secure containers (ASEC) or opaque binary blobs (OBB).
        ["asec", "list"] => ok("asec operation succeeded"),
        ["asec", ..] | ["obb", "path", ..] => {
            vec![(OP_FAILED_STORAGE_NOT_FOUND, "Container not found".into())]
        }
        ["obb", ..] => ok("obb operation succeeded"),
        // Not encrypted (cryptfs_crypto_complete: 1, "not encrypted").
        ["cryptfs", "cryptocomplete"] => ok("1"),
        ["cryptfs", "getpwtype"] => vec![(PASSWORD_TYPE_RESULT, "default".into())],
        // vold's CryptfsCmd always succeeds and puts the function's result
        // in the text, which callers read; a failure (-1) sends no field
        // (`getfield`: MountService then keeps its own locale). A failure
        // code here threw in MountService and stopped system_server.
        ["cryptfs", ..] => ok("-1"),
        _ => ok("Command succeeded"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn run(cmd: &str, made: &RefCell<Vec<PathBuf>>) -> Vec<(u32, String)> {
        let args: Vec<String> = cmd.split(' ').map(String::from).collect();
        answer(&args, Path::new("/c/root/data/media/0"), &|p| {
            made.borrow_mut().push(p.to_path_buf());
            true
        })
    }

    #[test]
    fn the_card_is_listed_mounted() {
        let made = RefCell::new(Vec::new());
        let r = run("volume list broadcast", &made);
        assert_eq!(r[0], (110, "sdcard /storage/sdcard 4".into()));
        assert_eq!(r[1].0, 200);
    }

    #[test]
    fn mkdirs_makes_the_directory_under_the_storage() {
        let made = RefCell::new(Vec::new());
        let r = run(
            "volume mkdirs /mnt/media_rw/sdcard/Android/data/org.x/files/",
            &made,
        );
        assert_eq!(r, vec![(200, "volume operation succeeded".into())]);
        assert_eq!(
            made.borrow()[0],
            PathBuf::from("/c/root/data/media/0/Android/data/org.x/files")
        );
        // Outside the card, or out of it: refused, nothing made.
        assert_eq!(run("volume mkdirs /data/system", &made)[0].0, 400);
        assert_eq!(
            run("volume mkdirs /storage/sdcard/../../x", &made)[0].0,
            400
        );
        assert_eq!(run("volume mkdirs /storage/sdcardx/a", &made)[0].0, 400);
        assert_eq!(made.borrow().len(), 1);
    }

    #[test]
    fn cryptfs_commands_succeed_with_their_result() {
        let made = RefCell::new(Vec::new());
        // MountService.copyLocaleFromMountService threw on a failure code.
        assert_eq!(
            run("cryptfs getfield SystemLocale", &made),
            vec![(200, "-1".into())]
        );
        assert_eq!(
            run("cryptfs cryptocomplete", &made),
            vec![(200, "1".into())]
        );
    }

    #[test]
    fn every_answer_ends_with_a_final_code() {
        let made = RefCell::new(Vec::new());
        for cmd in [
            "volume mount /storage/sdcard",
            "volume shared /storage/sdcard ums",
            "storage users /storage/sdcard",
            "asec list",
            "asec path x",
            "obb list",
            "cryptfs cryptocomplete",
            "cryptfs getpwtype",
            "cryptfs getfield x",
            "fstrim dotrim",
        ] {
            let r = run(cmd, &made);
            assert!(r.last().unwrap().0 >= 200, "{cmd}: {r:?}");
        }
    }
}

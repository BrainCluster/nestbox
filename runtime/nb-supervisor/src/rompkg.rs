//! ROM packages (card K5, docs/specs/container-layout.md section 3): import
//! with signature and checksum checks. Pure code, unit-tested on the build
//! machine; `nb-run rom import` and the app's ROM manager use it.
//!
//! A package (`<rom-id>.nbrom`) is an uncompressed tar with, in this order:
//!
//! 1. `rom.json`: the manifest;
//! 2. `rom.json.minisig`: minisign signature of the manifest (may be
//!    missing: an unsigned package);
//! 3. `rootfs.tar.zst`: the root file system, whose size and SHA-256 the
//!    manifest gives.
//!
//! The order lets the signature be checked before the large payload is
//! read, so a refused package costs nothing. Importing stores the three
//! files under `roms/<rom-id>/`; containers are made from them later.
//!
//! A ROM already installed is kept, except that a newer build of it
//! replaces it (card R8: the ROM update): both signed, the new
//! `build.version` greater. Virtual phones made from the old build keep
//! their own copy.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The project's ROM signing key (keys/rom-signing.pub). Its secret half is
/// kept outside the repository.
pub const PROJECT_KEY: &str = include_str!("../../../keys/rom-signing.pub");

/// The app's version for `min_app_version`.
pub const APP_VERSION: u32 = 1;

/// The only ABI the runtime runs (the app's `abiFilters`).
pub const HOST_ABI: &str = "arm64-v8a";
/// The guest code the runtime runs: its own ABI, and 32-bit arm (the
/// 32-bit loader; Android 4.4 ROMs have nothing else, card E4). Whether a
/// phone runs 32-bit code is the app's check, when a virtual phone starts:
/// a 32-bit ROM can be imported everywhere.
pub const GUEST_ABIS: &[&str] = &[HOST_ABI, "armeabi-v7a"];

const MANIFEST: &str = "rom.json";
const SIGNATURE: &str = "rom.json.minisig";
const ROOTFS: &str = "rootfs.tar.zst";
/// Marks an imported ROM whose package was not signed by a known key.
pub const UNVERIFIED_MARK: &str = "UNVERIFIED";
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_SIGNATURE: u64 = 4096;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Rootfs {
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

/// `rom.json`, container-layout.md section 3.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Manifest {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub android_api: u32,
    pub abis: Vec<String>,
    #[serde(default)]
    pub profile: Vec<String>,
    pub rootfs: Rootfs,
    #[serde(default)]
    pub init: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub boot_props: BTreeMap<String, String>,
    #[serde(default)]
    pub min_app_version: u32,
    /// Nestbox's own ROMs (`nb.py rom pack --from-build`); others have none.
    #[serde(default)]
    pub build: Option<Build>,
}

/// `build` in `rom.json`: which build of the ROM this is.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Build {
    /// The build day, `YYYY.MM.DD`: later builds compare greater.
    pub version: String,
}

impl Manifest {
    pub fn build_version(&self) -> Option<&str> {
        self.build.as_ref().map(|b| b.version.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Trust {
    /// Signed by [`PROJECT_KEY`] (or the key given to [`import`]).
    Verified,
    /// No signature; imported because the user confirmed it.
    Unverified,
}

#[derive(Debug, PartialEq)]
pub enum ImportError {
    /// No signature, and unsigned packages were not allowed. The user may
    /// confirm and import again.
    Unsigned,
    /// A signature that does not match: never imported.
    BadSignature(String),
    /// Not a package, or damaged.
    Corrupt(String),
    /// A valid package this app cannot use.
    Unsupported(String),
    /// A ROM with this id is already installed.
    Exists(String),
    Io(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Unsigned => write!(f, "the package is not signed"),
            ImportError::BadSignature(m) => write!(f, "the signature does not match: {m}"),
            ImportError::Corrupt(m) => write!(f, "damaged package: {m}"),
            ImportError::Unsupported(m) => write!(f, "unsupported ROM: {m}"),
            ImportError::Exists(id) => write!(f, "a ROM named {id} is already installed"),
            ImportError::Io(m) => write!(f, "{m}"),
        }
    }
}

fn io_err(what: &str, e: io::Error) -> ImportError {
    ImportError::Io(format!("{what}: {e}"))
}

/// Container and ROM ids: `[a-z0-9][a-z0-9-]{0,31}` (container-layout.md).
pub fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// A ROM file that is precompiled code in an `oat/<isa>/` directory
/// (`*.odex`, `*.vdex`, `*.art`), as a path relative to the guest's root;
/// None for any other file. Android 14's ART Service deletes such files
/// anywhere in an app's data when its cleanup does not know them, and a
/// virtual phone's whole system is in Nestbox's data, so `nb-run` restores
/// them from the ROM before a boot (container-layout.md section 4.1).
pub fn precompiled_path(name: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let parts: Vec<&std::ffi::OsStr> = name
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    let n = parts.len();
    if n < 3 || parts[n - 3] != "oat" {
        return None;
    }
    let file = Path::new(parts[n - 1]);
    match file.extension().and_then(|e| e.to_str()) {
        Some("odex" | "vdex" | "art") => Some(parts.iter().collect()),
        _ => None,
    }
}

/// Parses and checks a manifest.
pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, ImportError> {
    let m: Manifest = serde_json::from_slice(bytes)
        .map_err(|e| ImportError::Corrupt(format!("rom.json: {e}")))?;
    if m.version != 1 {
        return Err(ImportError::Unsupported(format!(
            "manifest version {}",
            m.version
        )));
    }
    if !valid_id(&m.id) {
        return Err(ImportError::Corrupt(format!("bad ROM id {:?}", m.id)));
    }
    if !m.abis.iter().any(|a| GUEST_ABIS.contains(&a.as_str())) {
        return Err(ImportError::Unsupported(format!(
            "built for {}, Nestbox runs {}",
            m.abis.join(", "),
            GUEST_ABIS.join(", ")
        )));
    }
    if m.min_app_version > APP_VERSION {
        return Err(ImportError::Unsupported("needs a newer Nestbox".into()));
    }
    // Profiles, boot properties and environment (card E0): a ROM this
    // runtime cannot boot as described is refused before its payload.
    crate::profile::Rom::from(&m)
        .check()
        .map_err(ImportError::Unsupported)?;
    if m.rootfs.sha256.len() != 64 || !m.rootfs.sha256.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(ImportError::Corrupt(
            "bad rootfs checksum in rom.json".into(),
        ));
    }
    Ok(m)
}

/// Checks `signature` (minisign text) over `manifest` with `public_key`
/// (minisign public key file text).
pub fn verify(manifest: &[u8], signature: &str, public_key: &str) -> Result<(), ImportError> {
    let pk = public_key
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("untrusted comment:"))
        .ok_or_else(|| ImportError::BadSignature("no public key".into()))
        .and_then(|l| {
            minisign_verify::PublicKey::from_base64(l)
                .map_err(|e| ImportError::BadSignature(format!("public key: {e}")))
        })?;
    let sig = minisign_verify::Signature::decode(signature)
        .map_err(|e| ImportError::BadSignature(format!("signature: {e}")))?;
    pk.verify(manifest, &sig, false)
        .map_err(|e| ImportError::BadSignature(e.to_string()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads at most `max` bytes of an entry.
fn read_small<R: Read>(e: &mut R, size: u64, max: u64, what: &str) -> Result<Vec<u8>, ImportError> {
    if size > max {
        return Err(ImportError::Corrupt(format!("{what} is {size} bytes")));
    }
    let mut v = Vec::with_capacity(size as usize);
    e.read_to_end(&mut v)
        .map_err(|e| ImportError::Corrupt(format!("{what}: {e}")))?;
    Ok(v)
}

/// Removes a half-written import on every exit but success.
struct Staging(Option<PathBuf>);

impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

/// Imports the package read from `src` into `roms/<rom-id>/`. The manifest
/// must be signed by `public_key` unless `allow_unsigned` (then the ROM is
/// marked [`Trust::Unverified`]); a signature that is present but wrong is
/// always refused. `progress` gets the rootfs bytes stored so far.
pub fn import<R: Read>(
    src: R,
    roms: &Path,
    public_key: &str,
    allow_unsigned: bool,
    mut progress: impl FnMut(u64, u64),
) -> Result<(Manifest, Trust), ImportError> {
    let mut ar = tar::Archive::new(src);
    let mut entries = ar
        .entries()
        .map_err(|e| ImportError::Corrupt(format!("not a ROM package: {e}")))?;
    let mut next = |what: &str| -> Result<tar::Entry<'_, R>, ImportError> {
        match entries.next() {
            Some(Ok(e)) => Ok(e),
            Some(Err(e)) => Err(ImportError::Corrupt(format!("{what}: {e}"))),
            None => Err(ImportError::Corrupt(format!("{what} missing"))),
        }
    };
    let name_of = |e: &tar::Entry<'_, R>| -> String {
        e.path()
            .map(|p| p.to_string_lossy().trim_start_matches("./").to_string())
            .unwrap_or_default()
    };

    let mut e = next(MANIFEST)?;
    if name_of(&e) != MANIFEST {
        return Err(ImportError::Corrupt(format!(
            "first entry is {:?}, not {MANIFEST}",
            name_of(&e)
        )));
    }
    let size = e.header().size().unwrap_or(u64::MAX);
    let manifest_bytes = read_small(&mut e, size, MAX_MANIFEST, MANIFEST)?;
    drop(e);
    let manifest = parse_manifest(&manifest_bytes)?;

    let mut e = next(ROOTFS)?;
    let mut signature = None;
    if name_of(&e) == SIGNATURE {
        let size = e.header().size().unwrap_or(u64::MAX);
        let s = read_small(&mut e, size, MAX_SIGNATURE, SIGNATURE)?;
        signature = Some(
            String::from_utf8(s)
                .map_err(|_| ImportError::Corrupt("signature is not text".into()))?,
        );
        drop(e);
        e = next(ROOTFS)?;
    }
    let trust = match &signature {
        Some(s) => {
            verify(&manifest_bytes, s, public_key)?;
            Trust::Verified
        }
        None if allow_unsigned => Trust::Unverified,
        None => return Err(ImportError::Unsigned),
    };
    if name_of(&e) != ROOTFS {
        return Err(ImportError::Corrupt(format!(
            "expected {ROOTFS}, found {:?}",
            name_of(&e)
        )));
    }
    let size = e.header().size().unwrap_or(u64::MAX);
    if size != manifest.rootfs.size {
        return Err(ImportError::Corrupt(format!(
            "{ROOTFS} is {size} bytes, rom.json says {}",
            manifest.rootfs.size
        )));
    }

    let dest = roms.join(&manifest.id);
    if dest.exists() && !replaces(&dest, &manifest, trust) {
        return Err(ImportError::Exists(manifest.id.clone()));
    }
    fs::create_dir_all(roms).map_err(|e| io_err("create the ROM folder", e))?;
    let tmp = roms.join(format!(".import-{}", manifest.id));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir(&tmp).map_err(|e| io_err("create the import folder", e))?;
    let mut staging = Staging(Some(tmp.clone()));

    let mut out = fs::File::create(tmp.join(ROOTFS)).map_err(|e| io_err("create rootfs", e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        let n = e
            .read(&mut buf)
            .map_err(|e| ImportError::Corrupt(format!("{ROOTFS}: {e}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])
            .map_err(|e| io_err("write rootfs", e))?;
        done += n as u64;
        progress(done, size);
    }
    if done != size {
        return Err(ImportError::Corrupt(format!(
            "{ROOTFS} ends after {done} of {size} bytes"
        )));
    }
    out.sync_all().map_err(|e| io_err("write rootfs", e))?;
    drop(out);
    let sum = hex(&hasher.finalize());
    if !sum.eq_ignore_ascii_case(&manifest.rootfs.sha256) {
        return Err(ImportError::Corrupt(format!(
            "{ROOTFS} checksum {sum} does not match rom.json"
        )));
    }
    fs::write(tmp.join(MANIFEST), &manifest_bytes).map_err(|e| io_err("write rom.json", e))?;
    match &signature {
        Some(s) => fs::write(tmp.join(SIGNATURE), s).map_err(|e| io_err("write signature", e))?,
        None => fs::write(tmp.join(UNVERIFIED_MARK), b"").map_err(|e| io_err("write mark", e))?,
    }
    if dest.exists() {
        // The update: the old build moves aside first, so a failure leaves
        // one of the two in place.
        let old = roms.join(format!(".old-{}", manifest.id));
        let _ = fs::remove_dir_all(&old);
        fs::rename(&dest, &old).map_err(|e| io_err("move the old build aside", e))?;
        if let Err(e) = fs::rename(&tmp, &dest) {
            let _ = fs::rename(&old, &dest);
            return Err(io_err("finish the import", e));
        }
        let _ = fs::remove_dir_all(&old);
    } else {
        fs::rename(&tmp, &dest).map_err(|e| io_err("finish the import", e))?;
    }
    staging.0 = None;
    Ok((manifest, trust))
}

/// Whether `new` may replace the ROM installed in `dir`: both verified and
/// `new` a later build. The installed manifest was checked when it was
/// imported.
fn replaces(dir: &Path, new: &Manifest, trust: Trust) -> bool {
    if trust != Trust::Verified
        || !dir.join(SIGNATURE).exists()
        || dir.join(UNVERIFIED_MARK).exists()
    {
        return false;
    }
    let Ok(old) = fs::read(dir.join(MANIFEST)) else {
        return false;
    };
    let Ok(old) = serde_json::from_slice::<Manifest>(&old) else {
        return false;
    };
    match (old.build_version(), new.build_version()) {
        (Some(o), Some(n)) => n > o,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    //! The fixtures were made with `nb-sign` and a test key whose public
    //! half is `fixtures/test-rom.pub` (its secret half was thrown away).
    use super::*;

    const TEST_KEY: &str = include_str!("../fixtures/test-rom.pub");
    const SIGNED: &[u8] = include_bytes!("../fixtures/rom.json");
    const SIGNATURE_TEXT: &str = include_str!("../fixtures/rom.json.minisig");
    /// What `fixtures/rom.json`'s rootfs size and checksum describe.
    const ROOTFS_BYTES: &[u8] = b"not really a zstd archive, but the checksum is what counts\n";

    #[test]
    fn precompiled_paths() {
        let p = |s: &str| precompiled_path(Path::new(s)).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(
            p("./system/framework/oat/arm64/services.odex").as_deref(),
            Some("system/framework/oat/arm64/services.odex")
        );
        assert!(p("system/priv-app/SystemUI/oat/arm64/SystemUI.vdex").is_some());
        assert!(p("system/app/Foo/oat/arm/Foo.art").is_some());
        // The boot image is not in an oat directory: ART Service keeps it.
        assert_eq!(p("system/framework/arm64/boot.oat"), None);
        assert_eq!(p("system/framework/arm64/boot.art"), None);
        assert_eq!(p("system/framework/oat/arm64/services.jar"), None);
        assert_eq!(p("oat/arm64"), None);
    }

    fn package(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in parts {
            let mut h = tar::Header::new_ustar();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, name, *data).unwrap();
        }
        b.into_inner().unwrap()
    }

    fn signed() -> Vec<u8> {
        package(&[
            (MANIFEST, SIGNED),
            (SIGNATURE, SIGNATURE_TEXT.as_bytes()),
            (ROOTFS, ROOTFS_BYTES),
        ])
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nb-rompkg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn run(
        pkg: &[u8],
        roms: &Path,
        allow_unsigned: bool,
    ) -> Result<(Manifest, Trust), ImportError> {
        import(pkg, roms, TEST_KEY, allow_unsigned, |_, _| {})
    }

    #[test]
    fn the_project_key_parses() {
        assert!(PROJECT_KEY.contains("minisign public key"));
        // A signature by the test key is not one by the project key.
        assert!(matches!(
            verify(SIGNED, SIGNATURE_TEXT, PROJECT_KEY),
            Err(ImportError::BadSignature(_))
        ));
    }

    #[test]
    fn a_valid_signed_package() {
        let roms = scratch("valid");
        let mut last = (0, 0);
        let (m, trust) =
            import(&signed()[..], &roms, TEST_KEY, false, |d, t| last = (d, t)).unwrap();
        assert_eq!(trust, Trust::Verified);
        assert_eq!(m.id, "test-rom");
        assert_eq!(last, (ROOTFS_BYTES.len() as u64, ROOTFS_BYTES.len() as u64));
        let dir = roms.join("test-rom");
        assert_eq!(fs::read(dir.join(ROOTFS)).unwrap(), ROOTFS_BYTES);
        assert_eq!(fs::read(dir.join(MANIFEST)).unwrap(), SIGNED);
        assert!(dir.join(SIGNATURE).exists());
        assert!(!dir.join(UNVERIFIED_MARK).exists());
        // Twice: refused, and the first stays.
        assert_eq!(
            run(&signed(), &roms, false),
            Err(ImportError::Exists("test-rom".into()))
        );
        assert!(dir.join(ROOTFS).exists());
        fs::remove_dir_all(&roms).unwrap();
    }

    #[test]
    fn a_newer_build_replaces_the_installed_one() {
        const KEY: &str = include_str!("../fixtures/update-rom.pub");
        let pkg = |v: &str| {
            let (m, s) = match v {
                "old" => (
                    &include_bytes!("../fixtures/rom-2026.01.10.json")[..],
                    include_str!("../fixtures/rom-2026.01.10.json.minisig"),
                ),
                _ => (
                    &include_bytes!("../fixtures/rom-2026.02.20.json")[..],
                    include_str!("../fixtures/rom-2026.02.20.json.minisig"),
                ),
            };
            package(&[
                (MANIFEST, m),
                (SIGNATURE, s.as_bytes()),
                (ROOTFS, ROOTFS_BYTES),
            ])
        };
        let imp = |p: &[u8], roms: &Path, unsigned: bool| import(p, roms, KEY, unsigned, |_, _| {});
        let roms = scratch("update");
        let dir = roms.join("test-rom");
        let version = |d: &Path| {
            parse_manifest(&fs::read(d.join(MANIFEST)).unwrap())
                .unwrap()
                .build_version()
                .map(String::from)
        };
        imp(&pkg("old"), &roms, false).unwrap();
        assert_eq!(version(&dir).as_deref(), Some("2026.01.10"));
        let (m, _) = imp(&pkg("new"), &roms, false).unwrap();
        assert_eq!(m.build_version(), Some("2026.02.20"));
        assert_eq!(version(&dir).as_deref(), Some("2026.02.20"));
        assert_eq!(fs::read(dir.join(ROOTFS)).unwrap(), ROOTFS_BYTES);
        // Nothing left beside it.
        assert_eq!(fs::read_dir(&roms).unwrap().count(), 1);
        // The same build again, or an older one: refused, the newer stays.
        for v in ["new", "old"] {
            assert_eq!(
                imp(&pkg(v), &roms, false),
                Err(ImportError::Exists("test-rom".into()))
            );
        }
        assert_eq!(version(&dir).as_deref(), Some("2026.02.20"));
        fs::remove_dir_all(&roms).unwrap();

        // An unsigned ROM installed under the id is never replaced, nor
        // does an unsigned package replace a signed one.
        let unsigned = |m: &[u8]| package(&[(MANIFEST, m), (ROOTFS, ROOTFS_BYTES)]);
        imp(
            &unsigned(include_bytes!("../fixtures/rom-2026.01.10.json")),
            &roms,
            true,
        )
        .unwrap();
        assert_eq!(
            imp(&pkg("new"), &roms, false),
            Err(ImportError::Exists("test-rom".into()))
        );
        fs::remove_dir_all(&roms).unwrap();
        imp(&pkg("old"), &roms, false).unwrap();
        assert_eq!(
            imp(
                &unsigned(include_bytes!("../fixtures/rom-2026.02.20.json")),
                &roms,
                true
            ),
            Err(ImportError::Exists("test-rom".into()))
        );
        // A ROM without a build version (the development image) is kept.
        fs::remove_dir_all(&roms).unwrap();
        imp(&unsigned(SIGNED), &roms, true).unwrap();
        fs::remove_file(dir.join(UNVERIFIED_MARK)).unwrap();
        fs::write(dir.join(SIGNATURE), SIGNATURE_TEXT).unwrap();
        assert_eq!(
            imp(&pkg("new"), &roms, false),
            Err(ImportError::Exists("test-rom".into()))
        );
        fs::remove_dir_all(&roms).unwrap();
    }

    #[test]
    fn unsigned_needs_confirmation() {
        let roms = scratch("unsigned");
        let pkg = package(&[(MANIFEST, SIGNED), (ROOTFS, ROOTFS_BYTES)]);
        assert_eq!(run(&pkg, &roms, false), Err(ImportError::Unsigned));
        assert!(!roms.join("test-rom").exists());
        let (_, trust) = run(&pkg, &roms, true).unwrap();
        assert_eq!(trust, Trust::Unverified);
        assert!(roms.join("test-rom").join(UNVERIFIED_MARK).exists());
        fs::remove_dir_all(&roms).unwrap();
    }

    #[test]
    fn a_changed_manifest_is_refused_even_when_unsigned_is_allowed() {
        let roms = scratch("tampered");
        let changed = String::from_utf8(SIGNED.to_vec())
            .unwrap()
            .replace("Test ROM", "Evil ROM");
        let pkg = package(&[
            (MANIFEST, changed.as_bytes()),
            (SIGNATURE, SIGNATURE_TEXT.as_bytes()),
            (ROOTFS, ROOTFS_BYTES),
        ]);
        assert!(matches!(
            run(&pkg, &roms, true),
            Err(ImportError::BadSignature(_))
        ));
        // Signed by someone else.
        let pkg = signed();
        assert!(matches!(
            import(&pkg[..], &roms, PROJECT_KEY, true, |_, _| {}),
            Err(ImportError::BadSignature(_))
        ));
        assert!(!roms.join("test-rom").exists());
    }

    #[test]
    fn corrupt_packages() {
        let roms = scratch("corrupt");
        // Payload changed after signing: the checksum catches it, and no
        // half-imported folder stays behind.
        let mut bad = ROOTFS_BYTES.to_vec();
        bad[0] ^= 1;
        let pkg = package(&[
            (MANIFEST, SIGNED),
            (SIGNATURE, SIGNATURE_TEXT.as_bytes()),
            (ROOTFS, &bad),
        ]);
        assert!(
            matches!(run(&pkg, &roms, false), Err(ImportError::Corrupt(m)) if m.contains("checksum"))
        );
        assert_eq!(fs::read_dir(&roms).unwrap().count(), 0);
        // Wrong length.
        let pkg = package(&[
            (MANIFEST, SIGNED),
            (SIGNATURE, SIGNATURE_TEXT.as_bytes()),
            (ROOTFS, b"short"),
        ]);
        assert!(matches!(
            run(&pkg, &roms, false),
            Err(ImportError::Corrupt(_))
        ));
        // Cut off in the middle of the payload: the end marker (1024
        // bytes) and the last 512-byte block go, but for its first 20 bytes.
        let whole = signed();
        assert!(matches!(
            run(&whole[..whole.len() - 1516], &roms, false),
            Err(ImportError::Corrupt(_))
        ));
        assert!(!roms.join("test-rom").exists());
        // Not a tar, or entries out of order.
        assert!(matches!(
            run(b"hello", &roms, false),
            Err(ImportError::Corrupt(_))
        ));
        let pkg = package(&[(ROOTFS, ROOTFS_BYTES), (MANIFEST, SIGNED)]);
        assert!(matches!(
            run(&pkg, &roms, false),
            Err(ImportError::Corrupt(_))
        ));
        assert!(!roms.join("test-rom").exists());
        let _ = fs::remove_dir_all(&roms);
    }

    #[test]
    fn manifests() {
        let ok = String::from_utf8(SIGNED.to_vec()).unwrap();
        assert_eq!(parse_manifest(ok.as_bytes()).unwrap().android_api, 25);
        let other_abi = ok.replace("\"arm64-v8a\"", "\"x86_64\"");
        assert!(matches!(
            parse_manifest(other_abi.as_bytes()),
            Err(ImportError::Unsupported(_))
        ));
        // A 32-bit-only ROM (Android 4.4) is accepted.
        let arm32 = ok.replace("\"arm64-v8a\"", "\"armeabi-v7a\", \"armeabi\"");
        assert!(parse_manifest(arm32.as_bytes()).is_ok());
        let newer = ok.replace("\"min_app_version\": 1", "\"min_app_version\": 99");
        assert!(matches!(
            parse_manifest(newer.as_bytes()),
            Err(ImportError::Unsupported(_))
        ));
        let bad_id = ok.replace("\"test-rom\"", "\"../x\"");
        assert!(matches!(
            parse_manifest(bad_id.as_bytes()),
            Err(ImportError::Corrupt(_))
        ));
        assert!(matches!(
            parse_manifest(b"{}"),
            Err(ImportError::Corrupt(_))
        ));
        assert!(
            valid_id("aosp-7-1")
                && valid_id("0")
                && !valid_id("-a")
                && !valid_id("A")
                && !valid_id("")
        );
    }
}

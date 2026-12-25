//! The kernel a Treble image is shown (card E9, docs/specs/container-layout.md
//! section 2.2).
//!
//! Android 8 and later check at boot that the kernel meets the framework's
//! compatibility matrix (libvintf: `uname` release, `/proc/config.gz`); when
//! it does not, system_server tells the user "There's an internal problem
//! with your device". The guest runs on the phone's kernel, which is
//! usually newer than any the image lists (Android 9 lists 4.4, 4.9 and
//! 4.14) and whose configuration an app cannot read. The kernel the guest
//! sees is Nestbox's, so it is the one the image asks for: a version its
//! matrix names (the phone kernel's own major.minor when the matrix has it,
//! otherwise the newest), with a configuration that has every option the
//! matrix requires.
//!
//! The other half of that contract is the vendor manifest, which lists the
//! HALs the image has. [`without_missing_omx`] corrects it where the image
//! lists the OMX codecs but does not have them.
//!
//! Pure code apart from [`for_image`] and [`without_missing_omx`],
//! unit-tested on the build machine.

use std::path::Path;

/// The kernel identity the guest is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Kernel {
    /// `uname` release, for example `4.14.42`.
    pub release: String,
    /// `/proc/config.gz`, uncompressed (zlib's `gzopen` reads plain files).
    pub config: String,
}

/// The kernel for the image under `root`: `None` for an image without a
/// framework compatibility matrix (Android 7 and older).
pub fn for_image(root: &Path) -> Option<Kernel> {
    let manifest = MANIFESTS
        .iter()
        .find_map(|p| std::fs::read_to_string(root.join(p)).ok());
    let level = manifest.as_deref().and_then(matrix_level);
    let mut paths = Vec::new();
    if let Some(l) = level {
        paths.push(format!("system/etc/vintf/compatibility_matrix.{l}.xml"));
    }
    paths.push("system/compatibility_matrix.xml".into());
    let host = host_release()
        .and_then(|r| parse_version(r.split('-').next()?))
        .map(|v| (v.0, v.1));
    paths
        .iter()
        .find_map(|p| std::fs::read_to_string(root.join(p)).ok())
        .and_then(|m| from_matrix_for(&m, host))
}

/// Where the image keeps its vendor manifest, under its root.
const MANIFESTS: [&str; 2] = ["vendor/etc/vintf/manifest.xml", "vendor/manifest.xml"];

const OMX: &str = "android.hardware.media.omx";

/// The changed files (path under the root, new text) of an image that lists the OMX codec service without having it: AOSP builds
/// the service for 32-bit only, so a 64-bit only emulator image (Android 12
/// and 13) has none. A client waits for a listed HAL for ever: mediaserver
/// did when it made the codec list, and then every process that asked for a
/// codec, MediaProvider with the shared storage among them. Not listed, OMX
/// is skipped and the codecs are Codec2's.
///
/// The files are the vendor manifest and the framework matrix it is checked
/// against (`target-level`; for the emulator's level 3 vendor, Android 10's),
/// where OMX is not optional: without the entry there too, system_server
/// shows its "internal problem" dialog at every boot.
pub fn without_missing_omx(root: &Path) -> Vec<(String, String)> {
    // An unreadable directory says nothing about the service.
    let Ok(mut hals) = std::fs::read_dir(root.join("vendor/bin/hw")) else {
        return Vec::new();
    };
    if hals.any(|e| e.map_or(true, |e| e.file_name().to_string_lossy().starts_with(OMX))) {
        return Vec::new();
    }
    let read = |p: &str| std::fs::read_to_string(root.join(p)).ok();
    let Some((path, xml)) = MANIFESTS.iter().find_map(|p| Some((*p, read(p)?))) else {
        return Vec::new();
    };
    let Some(manifest) = without_hal(&xml, OMX) else {
        return Vec::new();
    };
    let mut out = vec![(path.to_string(), manifest)];
    let matrix = attr(&xml, "<manifest", "target-level")
        .map(|l| format!("system/etc/vintf/compatibility_matrix.{l}.xml"));
    if let Some(p) = matrix
        && let Some(m) = read(&p).and_then(|m| without_hal(&m, OMX))
    {
        out.push((p, m));
    }
    out
}

/// `xml` without the `<hal>` entries named `name`; `None` if it has none.
fn without_hal(xml: &str, name: &str) -> Option<String> {
    const END: &str = "</hal>";
    let (mut out, mut rest, mut found) = (String::with_capacity(xml.len()), xml, false);
    while let Some(start) = rest.find("<hal ") {
        let Some(len) = rest[start..].find(END) else {
            break;
        };
        let end = start + len + END.len();
        let is_it =
            between(&rest[start..end], "<name>", "</name>").is_some_and(|n| n.trim() == name);
        found |= is_it;
        out.push_str(&rest[..if is_it { start } else { end }]);
        rest = &rest[end..];
    }
    out.push_str(rest);
    found.then_some(out)
}

/// The phone kernel's `uname` release (an app may not read
/// `/proc/sys/kernel/osrelease`).
#[cfg(unix)]
fn host_release() -> Option<String> {
    // SAFETY: uname fills the zeroed struct; its fields are NUL-terminated.
    unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut u) != 0 {
            return None;
        }
        let r = std::ffi::CStr::from_ptr(u.release.as_ptr());
        Some(r.to_string_lossy().into_owned())
    }
}

#[cfg(not(unix))]
fn host_release() -> Option<String> {
    None
}

/// The level of the framework matrix whose kernels the device's kernel must
/// meet: the device manifest's `<kernel target-level>` (Android 11: the
/// emulator's vendor is level 3 with a level 5 kernel, and the kernel is
/// checked against matrix 5), otherwise the manifest's own `target-level`.
fn matrix_level(manifest: &str) -> Option<String> {
    let kernel = manifest
        .find("<kernel")
        .and_then(|i| attr(&manifest[i..], "<kernel", "target-level"));
    kernel.or_else(|| attr(manifest, "<manifest", "target-level"))
}

/// One `<kernel>` entry of a matrix.
struct Entry {
    version: (u32, u32, u32),
    conditions: Vec<Config>,
    configs: Vec<Config>,
}

#[derive(Debug, Clone, PartialEq)]
struct Config {
    key: String,
    ty: String,
    value: String,
}

impl Config {
    /// The line of a kernel `.config`, or `None` for an option that must be
    /// off (an absent option is off).
    fn line(&self) -> Option<String> {
        match self.ty.as_str() {
            "tristate" if self.value == "n" => None,
            "string" => Some(format!("{}=\"{}\"", self.key, self.value)),
            // The lower bound of a range.
            "range" => Some(format!(
                "{}={}",
                self.key,
                self.value.split('-').next().unwrap_or("")
            )),
            _ => Some(format!("{}={}", self.key, self.value)),
        }
    }
}

/// The kernel that meets a framework compatibility matrix: its newest
/// version, the options of every entry for it whose conditions hold (on an
/// arm64 kernel).
pub fn from_matrix(xml: &str) -> Option<Kernel> {
    from_matrix_for(xml, None)
}

/// [`from_matrix`], preferring the newest version with the host kernel's
/// major.minor, so that a guest which tunes itself by `uname` sees the
/// features the real kernel has.
pub fn from_matrix_for(xml: &str, host: Option<(u32, u32)>) -> Option<Kernel> {
    let entries = kernels(xml);
    let same = entries
        .iter()
        .map(|e| e.version)
        .filter(|v| Some((v.0, v.1)) == host)
        .max();
    let version = same.or_else(|| entries.iter().map(|e| e.version).max())?;
    let mine: Vec<&Entry> = entries.iter().filter(|e| e.version == version).collect();
    let mut set = vec![Config {
        key: "CONFIG_ARM64".into(),
        ty: "tristate".into(),
        value: "y".into(),
    }];
    let mut taken = vec![false; mine.len()];
    // A conditional entry's options can satisfy another's conditions.
    loop {
        let mut more = false;
        for (i, e) in mine.iter().enumerate() {
            if taken[i] || !e.conditions.iter().all(|c| holds(&set, c)) {
                continue;
            }
            taken[i] = true;
            more = true;
            for c in &e.configs {
                match set.iter_mut().find(|s| s.key == c.key) {
                    Some(s) => *s = c.clone(),
                    None => set.push(c.clone()),
                }
            }
        }
        if !more {
            break;
        }
    }
    let mut config =
        String::from("# Nestbox: the options the image's compatibility matrix requires\n");
    for c in &set {
        if let Some(l) = c.line() {
            config.push_str(&l);
            config.push('\n');
        }
    }
    Some(Kernel {
        release: format!("{}.{}.{}", version.0, version.1, version.2),
        config,
    })
}

fn holds(set: &[Config], c: &Config) -> bool {
    match set.iter().find(|s| s.key == c.key) {
        Some(s) => s.value == c.value,
        None => c.ty == "tristate" && c.value == "n",
    }
}

fn kernels(xml: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<kernel ") {
        rest = &rest[start..];
        let Some(tag_end) = rest.find('>') else { break };
        let tag = &rest[..=tag_end];
        let version = attr(tag, "<kernel", "version").and_then(|v| parse_version(&v));
        let body = if tag.ends_with("/>") {
            ""
        } else {
            let b = &rest[tag_end + 1..];
            &b[..b.find("</kernel>").unwrap_or(b.len())]
        };
        rest = &rest[tag_end + 1 + body.len()..];
        let Some(version) = version else { continue };
        let (conditions, configs) = match (body.find("<conditions>"), body.find("</conditions>")) {
            (Some(a), Some(b)) if a < b => (
                configs(&body[a..b]),
                configs(&format!("{}{}", &body[..a], &body[b..])),
            ),
            _ => (Vec::new(), configs(body)),
        };
        out.push(Entry {
            version,
            conditions,
            configs,
        });
    }
    out
}

fn configs(s: &str) -> Vec<Config> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(a) = rest.find("<config>") {
        let after = &rest[a + 8..];
        let Some(b) = after.find("</config>") else {
            break;
        };
        let c = &after[..b];
        rest = &after[b..];
        let Some(key) = between(c, "<key>", "</key>") else {
            continue;
        };
        let Some(v) = c.find("<value") else { continue };
        let vt = &c[v..];
        let Some(close) = vt.find('>') else { continue };
        let ty = attr(&vt[..=close], "<value", "type").unwrap_or_default();
        let value = if vt[..=close].ends_with("/>") {
            String::new()
        } else {
            between(vt, ">", "</value>").unwrap_or_default()
        };
        out.push(Config {
            key: key.trim().into(),
            ty,
            value: value.trim().into(),
        });
    }
    out
}

fn between(s: &str, open: &str, close: &str) -> Option<String> {
    let a = s.find(open)? + open.len();
    let b = s[a..].find(close)?;
    Some(s[a..a + b].to_string())
}

/// The value of `name="..."` in the first tag starting with `tag`.
fn attr(s: &str, tag: &str, name: &str) -> Option<String> {
    let t = &s[s.find(tag)?..];
    let t = &t[..t.find('>')?];
    let pat = format!(" {name}=\"");
    let a = t.find(&pat)? + pat.len();
    let b = t[a..].find('"')?;
    Some(t[a..a + b].to_string())
}

fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.split('.').map(|p| p.parse().ok());
    Some((it.next()??, it.next()??, it.next().flatten().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MATRIX: &str = r#"<compatibility-matrix version="1.0" type="framework" level="3">
    <kernel version="4.9.84">
        <config>
            <key>CONFIG_OLD</key>
            <value type="tristate">y</value>
        </config>
    </kernel>
    <kernel version="4.14.42">
        <config>
            <key>CONFIG_ANDROID_BINDER_DEVICES</key>
            <value type="string">binder,hwbinder,vndbinder</value>
        </config>
        <config>
            <key>CONFIG_DEVMEM</key>
            <value type="tristate">n</value>
        </config>
        <config>
            <key>CONFIG_HZ</key>
            <value type="int">0x64</value>
        </config>
        <config>
            <key>CONFIG_EMPTY</key>
            <value type="string"/>
        </config>
    </kernel>
    <kernel version="4.14.42">
        <conditions>
            <config>
                <key>CONFIG_ARM</key>
                <value type="tristate">y</value>
            </config>
        </conditions>
        <config>
            <key>CONFIG_AEABI</key>
            <value type="tristate">y</value>
        </config>
    </kernel>
    <kernel version="4.14.42">
        <conditions>
            <config>
                <key>CONFIG_ARM64</key>
                <value type="tristate">y</value>
            </config>
        </conditions>
        <config>
            <key>CONFIG_ARMV8_DEPRECATED</key>
            <value type="tristate">y</value>
        </config>
        <config>
            <key>CONFIG_RANGE</key>
            <value type="range">8-16</value>
        </config>
    </kernel>
</compatibility-matrix>"#;

    #[test]
    fn the_newest_kernel_with_the_arm64_options() {
        let k = from_matrix(MATRIX).unwrap();
        assert_eq!(k.release, "4.14.42");
        let lines: Vec<&str> = k.config.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "CONFIG_ARM64=y",
                "CONFIG_ANDROID_BINDER_DEVICES=\"binder,hwbinder,vndbinder\"",
                "CONFIG_HZ=0x64",
                "CONFIG_EMPTY=\"\"",
                "CONFIG_ARMV8_DEPRECATED=y",
                "CONFIG_RANGE=8",
            ]
        );
    }

    #[test]
    fn the_host_kernels_series_when_listed() {
        assert_eq!(
            from_matrix_for(MATRIX, Some((4, 9))).unwrap().release,
            "4.9.84"
        );
        assert_eq!(
            from_matrix_for(MATRIX, Some((4, 19))).unwrap().release,
            "4.14.42"
        );
    }

    #[test]
    fn the_kernels_own_level() {
        let m = r#"<manifest version="2.0" type="device" target-level="3">
    <hal format="hidl"><name>a</name></hal>
    <kernel target-level="5"/>
</manifest>"#;
        assert_eq!(matrix_level(m).as_deref(), Some("5"));
        let old = r#"<manifest version="1.0" type="device" target-level="3"><hal/></manifest>"#;
        assert_eq!(matrix_level(old).as_deref(), Some("3"));
    }

    #[test]
    fn a_hal_leaves_the_manifest() {
        let hal = |n: &str| format!("<hal format=\"hidl\">\n<name>{n}</name>\n</hal>");
        let m = format!("<manifest>{}{}{}</manifest>", hal("a"), hal(OMX), hal("b"));
        let want = format!("<manifest>{}{}</manifest>", hal("a"), hal("b"));
        assert_eq!(without_hal(&m, OMX), Some(want.clone()));
        assert_eq!(without_hal(&want, OMX), None);
        assert_eq!(without_missing_omx(Path::new("/nonexistent")), []);
    }

    #[test]
    fn missing_omx_leaves_the_manifest_and_its_matrix() {
        let root = std::env::temp_dir().join(format!("nb-vintf-{}", std::process::id()));
        for d in ["vendor/bin/hw", "vendor/etc/vintf", "system/etc/vintf"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let omx = format!("<hal format=\"hidl\"><name>{OMX}</name></hal>");
        let m = |s: &str| {
            format!(
                "<manifest type=\"device\" target-level=\"3\">{s}<kernel target-level=\"5\"/></manifest>"
            )
        };
        let c = |s: &str| format!("<compatibility-matrix level=\"3\">{s}</compatibility-matrix>");
        let matrix = "system/etc/vintf/compatibility_matrix.3.xml";
        std::fs::write(root.join(MANIFESTS[0]), m(&omx)).unwrap();
        std::fs::write(root.join(matrix), c(&omx)).unwrap();
        let got = without_missing_omx(&root);
        std::fs::write(
            root.join("vendor/bin/hw")
                .join(format!("{OMX}@1.0-service")),
            "",
        )
        .unwrap();
        let with_service = without_missing_omx(&root);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            got,
            [
                (MANIFESTS[0].to_string(), m("")),
                (matrix.to_string(), c(""))
            ]
        );
        assert_eq!(with_service, []);
    }

    #[test]
    fn no_kernel_entries_no_kernel() {
        assert_eq!(from_matrix("<compatibility-matrix/>"), None);
        assert_eq!(for_image(Path::new("/nonexistent")), None);
    }

    #[test]
    fn android_9s_matrix() {
        let k = from_matrix(include_str!("../fixtures/compatibility_matrix.3.xml")).unwrap();
        assert_eq!(k.release, "4.14.42");
        assert!(k.config.contains("\nCONFIG_ANDROID_BINDER_IPC=y\n"));
        assert!(k.config.contains("\nCONFIG_ARMV8_DEPRECATED=y\n"));
        assert!(!k.config.contains("CONFIG_AEABI"));
        assert!(!k.config.contains("=n\n"));
    }
}

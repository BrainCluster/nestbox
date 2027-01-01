//! Per-version profiles (card E0, docs/specs/container-layout.md section
//! 2.1): what a ROM's manifest says about the guest, turned into what the
//! boot needs. Pure code, unit-tested on the build machine; `nb-run run`
//! uses it at boot and `rompkg` at import.
//!
//! From the manifest:
//!
//! - `profile`: names of shim behaviours, to `ProcState.profile` bits. A
//!   name this runtime does not implement yet refuses the ROM at import,
//!   rather than failing somewhere in the guest's boot.
//! - `boot_props`: the properties a boot loader and kernel would give the
//!   guest. `ro.hardware`, `ro.boot.*` and `ro.kernel.*` go on the kernel
//!   command line, where init takes them from; the rest are added to the
//!   guest's `default.prop`.
//! - `env`: added to the first guest process's environment.
//!
//! A container keeps a copy of its ROM's manifest (`<container>/rom.json`,
//! made by `nb-run extract --rom`). One without it, made before E0, gets
//! [`Rom::legacy`]: the Android 7.1 emulator profile every container had.

use serde::Deserialize;
use std::collections::BTreeMap;

/// Emulator pipe devices, `/dev/eac` and the emulator image's HAL names.
pub const GOLDFISH: u32 = nb_abi::PROFILE_GOLDFISH;
/// `/dev/alarm` (Android 5.x and older): card D4.
pub const LEGACY_ALARM: u32 = nb_abi::PROFILE_LEGACY_ALARM;
/// `/dev/log/*` (Android 4.4 and older): card D4.
pub const LEGACY_LOGGER: u32 = nb_abi::PROFILE_LEGACY_LOGGER;
/// hwbinder and vndbinder contexts (Android 8 and later): card B11.
pub const HWBINDER: u32 = nb_abi::PROFILE_HWBINDER;
/// The loader copies ELF segments into anonymous memory (SP1 section 5).
pub const ANON_COPY: u32 = nb_abi::PROFILE_ANON_COPY;
/// Log unhandled and failing traps: `nb-run run --trace`, not a ROM's.
pub const TRACE: u32 = nb_abi::PROFILE_TRACE;
pub const VOLD_STUB: u32 = nb_abi::PROFILE_VOLD_STUB;
/// Binder protocol 7 (Android 4.4 and older): card E4.
pub const BINDER7: u32 = nb_abi::PROFILE_BINDER7;
/// The guest runs on one CPU: card E4.
pub const UNIPROCESSOR: u32 = nb_abi::PROFILE_UNIPROCESSOR;

/// Profile names, their bits, and whether this runtime implements them.
const NAMES: [(&str, u32, bool); 7] = [
    ("goldfish", GOLDFISH, true),
    ("legacy-alarm", LEGACY_ALARM, false),
    ("legacy-logger", LEGACY_LOGGER, true),
    ("hwbinder", HWBINDER, true),
    ("anon-copy", ANON_COPY, false),
    ("trace", TRACE, false),
    ("uniprocessor", UNIPROCESSOR, true),
];

/// The part of `rom.json` the boot uses.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Rom {
    pub android_api: u32,
    #[serde(default)]
    pub profile: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub boot_props: BTreeMap<String, String>,
}

/// The boot's options that change what the guest is told.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Options {
    /// The guest renders through the host's GPU (`--gpu`).
    pub gpu: bool,
    /// The host offers OpenGL ES 3 to the guest (`--gles3`).
    pub gles3: bool,
    /// Apps may use su (`--su`, card R7).
    pub su: bool,
    /// Log traps (`--trace`).
    pub trace: bool,
}

/// What the boot gives the guest.
#[derive(Debug, Clone, PartialEq)]
pub struct Boot {
    /// `ProcState.profile`.
    pub bits: u32,
    /// `/proc/cmdline`, ending in a newline.
    pub cmdline: String,
    /// `ro.hardware`: names the guest's `fstab.<hardware>` and its HALs.
    pub hardware: String,
    /// Added to `default.prop`, in order.
    pub props: Vec<(String, String)>,
    /// Added to the first process's environment, in order.
    pub env: Vec<(String, String)>,
    /// The first process's `PATH`: what the version's init gives its
    /// services.
    pub path: &'static str,
}

/// Differences of older Android versions that the supervisor serves (card
/// E5; [Rom::compat]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Compat {
    /// dnsproxyd answers `getaddrinfo` in Android 5's format
    /// (netproto::encode_addrinfo_legacy); 6.0 changed it.
    pub legacy_addrinfo: bool,
    /// The rate the emulator image's HAL plays at on `/dev/eac`: 44.1 kHz
    /// in Android 5 (audio_hw_generic), 48 kHz in goldfish_legacy (7.1,
    /// 9). The supervisor converts it for the app's player.
    pub eac_rate: u32,
    /// Binder protocol 7: the broker reads and writes 32-bit structures.
    pub binder7: bool,
    /// The ROM was built for one CPU: the supervisor keeps the guest on one
    /// (`uniprocessor`, card E4).
    pub uniprocessor: bool,
    /// Android 4.4 finds its network as Ethernet through netd's interface
    /// list (card E4); later versions get it from NestboxNet.
    pub legacy_ethernet: bool,
    /// Every process of Android 11's test builds tries `@jdwp-control`,
    /// adbd's, every two seconds until something listens there.
    pub jdwp: bool,
    /// The sensors HAL of Android 12 and later complains, many times a
    /// second, about an enabled sensor without a reading.
    pub first_reading: bool,
}

/// Init's `PATH` in Android 7.1.
pub const PATH_7: &str = "/sbin:/vendor/bin:/system/sbin:/system/bin:/system/xbin";
/// Android 8 and later (bionic's `_PATH_DEFPATH`): the vendor's programs
/// last. Android 9's `/vendor/bin/sh` replaces `PATH` with the vendor's
/// directories, so a plain `sh` must find the system's first.
pub const PATH_8: &str =
    "/sbin:/system/sbin:/system/bin:/system/xbin:/odm/bin:/vendor/bin:/vendor/xbin";

/// The kernel command line's words that are Nestbox's own: a ROM cannot set
/// them.
const OURS: [&str; 3] = [
    "ro.boot.selinux",
    "ro.boot.nestbox.su",
    "ro.kernel.qemu.gles",
];

/// Environment variables the first process gets from `nb-run` itself.
const OWN_ENV: [&str; 8] = [
    "PATH",
    "ANDROID_ROOT",
    "ANDROID_DATA",
    "HOME",
    "INIT_SECOND_STAGE",
    "TERM",
    "INIT_STARTED_AT",
    "INIT_SELINUX_TOOK",
];

impl Rom {
    /// The SELinux classes and permissions the fake selinuxfs must define
    /// (`class/<name>/index`, `class/<name>/perms/<perm>`), one class per
    /// line: Android 5's libselinux denies a check of a class it cannot
    /// find (from 6.0 on it allows it, as `deny_unknown` is 0), and
    /// servicemanager refused every service. Their numbers do not matter:
    /// the shim's `access` answer allows every permission.
    pub fn selinux_classes(&self) -> Option<&'static str> {
        (self.android_api < 23).then_some(include_str!("selinux_classes_5.txt"))
    }

    /// What the supervisor's devices and services must do differently for
    /// this ROM's Android version.
    pub fn compat(&self) -> Compat {
        Compat {
            legacy_addrinfo: self.android_api < 23,
            eac_rate: if self.android_api < 23 {
                44_100
            } else {
                48_000
            },
            binder7: self.android_api < 21,
            uniprocessor: self.profile.iter().any(|p| p == "uniprocessor"),
            legacy_ethernet: self.android_api < 21,
            jdwp: self.android_api == 30,
            first_reading: self.android_api >= 31,
        }
    }

    /// Reads a container's copy of its ROM's manifest.
    pub fn parse(bytes: &[u8]) -> Result<Rom, String> {
        let r: Rom = serde_json::from_slice(bytes).map_err(|e| format!("rom.json: {e}"))?;
        r.check()?;
        Ok(r)
    }

    /// A container made before card E0, which has no `rom.json`: every
    /// ROM until then was Android 7.1 with the emulator's hardware.
    pub fn legacy() -> Rom {
        Rom {
            android_api: 25,
            profile: vec!["goldfish".into()],
            env: BTreeMap::new(),
            boot_props: [("ro.hardware", "ranchu"), ("ro.kernel.qemu", "1")]
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        }
    }

    /// The profile's bits; an error names what this runtime cannot do.
    pub fn bits(&self) -> Result<u32, String> {
        let mut bits = 0;
        for name in &self.profile {
            match NAMES.iter().find(|(n, _, _)| n == name) {
                None => return Err(format!("unknown profile {name:?}")),
                Some((_, _, false)) => {
                    return Err(format!("profile {name:?} needs a newer Nestbox"));
                }
                Some((_, bit, true)) => bits |= bit,
            }
        }
        Ok(bits)
    }

    /// Everything a ROM may not say: checked at import and at boot.
    pub fn check(&self) -> Result<(), String> {
        self.bits()?;
        // Android 7 keeps property names under 32 bytes (PROP_NAME_MAX);
        // Android 8 lifted that for all but ro. properties' values.
        let name_max = if self.android_api < 26 {
            31
        } else {
            usize::MAX
        };
        for (k, v) in &self.boot_props {
            let name_ok = !k.is_empty()
                && k.len() <= name_max
                && k.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-@:".contains(&c))
                && !k.starts_with('.')
                && !k.ends_with('.');
            if !name_ok {
                return Err(format!("bad boot property name {k:?}"));
            }
            // PROP_VALUE_MAX is 92; a value on the command line has no spaces.
            if v.len() > 91 || !v.bytes().all(|c| c.is_ascii_graphic()) {
                return Err(format!("bad value for boot property {k}: {v:?}"));
            }
            if OURS
                .iter()
                .any(|o| k == o || k.starts_with(&format!("{o}.")))
            {
                return Err(format!("boot property {k} is set by Nestbox"));
            }
        }
        for (k, v) in &self.env {
            let ok = !k.is_empty()
                && !k.as_bytes()[0].is_ascii_digit()
                && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                && !v.contains('\0');
            if !ok {
                return Err(format!("bad environment variable {k:?}"));
            }
            if OWN_ENV.contains(&k.as_str()) {
                return Err(format!("environment variable {k} is set by Nestbox"));
            }
        }
        Ok(())
    }

    /// What the boot gives the guest of this ROM.
    pub fn boot(&self, o: Options) -> Result<Boot, String> {
        self.check()?;
        let mut bits = self.bits()?;
        if o.trace {
            bits |= TRACE;
        }
        // Android 5's SD card is vold's to mount, from a block device the
        // container does not have (container-layout.md section 2.5).
        if self.android_api < 23 {
            bits |= VOLD_STUB;
        }
        // Android 4.4's binder is protocol 7, its structures 32-bit
        // (binder-wire.md addendum E4).
        if self.android_api < 21 {
            bits |= BINDER7;
        }
        // Before logd (Android 5), liblog writes to /dev/log/<buffer>.
        if self.android_api < 21 {
            bits |= LEGACY_LOGGER;
        }
        // Android 4.4's apps expect the bottom-up memory layout.
        if self.android_api < 21 {
            bits |= nb_abi::PROFILE_LEGACY_MMAP;
        }
        // Android 14's init has no flattened APEX modules any more.
        if self.android_api >= 34 {
            bits |= nb_abi::PROFILE_APEXD;
        }
        // Init 7.1 sets ro.boot.X from androidboot.X, ro.hardware from
        // androidboot.hardware, and, with qemu=1, ro.kernel.X from X.
        let mut boot_words = Vec::new();
        let mut kernel_words = Vec::new();
        let mut props = Vec::new();
        for (k, v) in &self.boot_props {
            if k == "ro.hardware" {
                boot_words.insert(0, format!("androidboot.hardware={v}"));
            } else if let Some(b) = k.strip_prefix("ro.boot.") {
                boot_words.push(format!("androidboot.{b}={v}"));
            } else if let Some(n) = k.strip_prefix("ro.kernel.") {
                kernel_words.push(format!("{n}={v}"));
            } else {
                props.push((k.clone(), v.clone()));
            }
        }
        let mut words = boot_words;
        // The guest's SELinux is the shim's permissive fake.
        words.push("androidboot.selinux=permissive".into());
        words.extend(kernel_words);
        // Android 12 and later ask ro.boot.qemu whether this is the
        // emulator (ro.kernel.qemu before): the framework's clipboard link
        // to the host (clipboard-keyboard.md section 2).
        if self.android_api >= 31
            && bits & GOLDFISH != 0
            && !self.boot_props.contains_key("ro.boot.qemu")
        {
            words.push("androidboot.qemu=1".into());
            // The image's goldfish-logcat service passes ro.boot.logcat to
            // logcat, writes to a console the guest has not, and without
            // the property failed and started again every 5 s for good. The
            // kernel's log buffer, which is empty here, keeps it asleep.
            words.push("androidboot.logcat=-bkernel".into());
        }
        // Becomes ro.kernel.qemu.gles, which the emulator image's EGL
        // loader and gralloc read.
        if o.gpu && bits & GOLDFISH != 0 {
            words.push("qemu.gles=1".into());
            // The image's init makes one of them ro.opengles.version (3.0),
            // which the framework's feature list has: Android 9 to 11 the
            // first, later ones the second.
            if o.gles3 && self.android_api >= 28 {
                words.push("qemu.opengles.version=196608".into());
                words.push("androidboot.opengles.version=196608".into());
            }
        }
        if o.su {
            words.push("androidboot.nestbox.su=1".into());
        }
        let hardware = self
            .boot_props
            .get("ro.hardware")
            .cloned()
            .unwrap_or_else(|| "nestbox".into());
        Ok(Boot {
            bits,
            cmdline: words.join(" ") + "\n",
            hardware,
            props,
            env: self
                .env
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            path: if self.android_api >= 26 {
                PATH_8
            } else {
                PATH_7
            },
        })
    }
}

impl From<&crate::rompkg::Manifest> for Rom {
    fn from(m: &crate::rompkg::Manifest) -> Rom {
        Rom {
            android_api: m.android_api,
            profile: m.profile.clone(),
            env: m.env.clone(),
            boot_props: m.boot_props.clone(),
        }
    }
}

/// The variables an init script `export`s (`export NAME VALUE` lines, as
/// in Android 4.4's `init.rc` and later versions' `init.environ.rc`).
/// Commands that join a running guest (`nb-run run` without `--boot`) get
/// them, as adb's shell does from init: Dalvik needs `BOOTCLASSPATH`.
pub fn init_exports(script: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in script.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("export") {
            continue;
        }
        let (Some(k), Some(v), None) = (words.next(), words.next(), words.next()) else {
            continue;
        };
        if !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        // A later export wins, as in init.
        out.retain(|(o, _)| o != k);
        out.push((k.to_string(), v.to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports() {
        let rc = "on init\n    export PATH /sbin:/system/bin\n    export BOOTCLASSPATH /system/framework/core.jar:/system/framework/ext.jar\n    # export NOT this\n    export EXTERNAL_STORAGE /storage/emulated/legacy\n    export EXTERNAL_STORAGE /sdcard\n    export BAD-NAME x\n    export TWO words here\n";
        assert_eq!(
            init_exports(rc),
            [
                ("PATH".to_string(), "/sbin:/system/bin".to_string()),
                (
                    "BOOTCLASSPATH".to_string(),
                    "/system/framework/core.jar:/system/framework/ext.jar".to_string()
                ),
                ("EXTERNAL_STORAGE".to_string(), "/sdcard".to_string()),
            ]
        );
    }

    #[test]
    fn android_5_gets_its_compat() {
        let mut rom = Rom::legacy();
        assert_eq!(
            rom.compat(),
            Compat {
                legacy_addrinfo: false,
                eac_rate: 48_000,
                binder7: false,
                uniprocessor: false,
                legacy_ethernet: false,
                jdwp: false,
                first_reading: false,
            }
        );
        rom.android_api = 22;
        assert_eq!(
            rom.compat(),
            Compat {
                legacy_addrinfo: true,
                eac_rate: 44_100,
                binder7: false,
                uniprocessor: false,
                legacy_ethernet: false,
                jdwp: false,
                first_reading: false,
            }
        );
        // Android 4.4: binder protocol 7, in the broker and the shim.
        rom.android_api = 19;
        assert!(rom.compat().binder7);
        let o = Options::default();
        assert_ne!(rom.boot(o).unwrap().bits & BINDER7, 0);
        assert_ne!(rom.boot(o).unwrap().bits & nb_abi::PROFILE_LEGACY_MMAP, 0);
        rom.android_api = 21;
        assert!(!rom.compat().binder7);
        assert_eq!(rom.boot(o).unwrap().bits & BINDER7, 0);
        assert_eq!(rom.boot(o).unwrap().bits & nb_abi::PROFILE_LEGACY_MMAP, 0);
    }

    #[test]
    fn android_5_gets_the_vold_stub() {
        let mut rom = Rom::legacy();
        let o = || Options {
            gpu: false,
            gles3: false,
            su: false,
            trace: false,
        };
        assert_eq!(rom.boot(o()).unwrap().bits & VOLD_STUB, 0);
        rom.android_api = 22;
        assert_ne!(rom.boot(o()).unwrap().bits & VOLD_STUB, 0);
    }

    #[test]
    fn android_5_gets_selinux_classes() {
        let mut rom = Rom::legacy();
        assert!(rom.selinux_classes().is_none());
        rom.android_api = 22;
        let t = rom.selinux_classes().unwrap();
        let lines: Vec<&str> = t.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(lines.len(), 86);
        assert!(lines.contains(&"service_manager add find list"));
        assert!(lines.contains(&"property_service set"));
        // A permission is a bit of a 32-bit vector.
        assert!(lines.iter().all(|l| l.split(' ').count() - 1 <= 32));
    }

    /// The command line `nb-run` wrote before card E0, for each option.
    fn before_e0(gpu: bool, su: bool) -> String {
        format!(
            "androidboot.hardware=ranchu androidboot.selinux=permissive qemu=1{}{}\n",
            if gpu { " qemu.gles=1" } else { "" },
            if su { " androidboot.nestbox.su=1" } else { "" }
        )
    }

    fn manifest(bytes: &[u8]) -> Rom {
        Rom::from(&crate::rompkg::parse_manifest(bytes).unwrap())
    }

    #[test]
    fn the_real_manifests_are_what_import_reads() {
        for bytes in [
            &include_bytes!("../fixtures/manifest-aosp-7-1-dev.json")[..],
            &include_bytes!("../fixtures/manifest-nbox-7-1-arm64.json")[..],
        ] {
            assert_eq!(manifest(bytes), Rom::parse(bytes).unwrap());
            assert_eq!(Rom::parse(bytes).unwrap(), Rom::legacy());
        }
    }

    #[test]
    fn android_7_1_boots_as_before() {
        // The development image, Nestbox's own ROM, and containers without
        // a copy of their manifest.
        let roms = [
            Rom::parse(include_bytes!("../fixtures/manifest-aosp-7-1-dev.json")).unwrap(),
            Rom::parse(include_bytes!("../fixtures/manifest-nbox-7-1-arm64.json")).unwrap(),
            Rom::legacy(),
        ];
        for rom in &roms {
            for gpu in [false, true] {
                for su in [false, true] {
                    for trace in [false, true] {
                        let b = rom
                            .boot(Options {
                                gpu,
                                su,
                                trace,
                                ..Options::default()
                            })
                            .unwrap();
                        assert_eq!(b.cmdline, before_e0(gpu, su));
                        assert_eq!(b.bits, GOLDFISH | if trace { TRACE } else { 0 });
                        assert_eq!(b.hardware, "ranchu");
                        assert!(b.props.is_empty() && b.env.is_empty());
                        assert_eq!(b.path, PATH_7);
                    }
                }
            }
        }
    }

    #[test]
    fn boot_props_go_where_init_reads_them() {
        let mut rom = Rom::legacy();
        rom.boot_props
            .insert("ro.boot.serialno".into(), "NB1".into());
        rom.boot_props
            .insert("ro.kernel.android.qemud".into(), "1".into());
        rom.boot_props
            .insert("ro.config.low_ram".into(), "false".into());
        rom.env
            .insert("ANDROID_ASSETS".into(), "/system/app".into());
        let b = rom.boot(Options::default()).unwrap();
        assert_eq!(
            b.cmdline,
            "androidboot.hardware=ranchu androidboot.serialno=NB1 \
             androidboot.selinux=permissive android.qemud=1 qemu=1\n"
        );
        assert_eq!(b.props, [("ro.config.low_ram".into(), "false".into())]);
        assert_eq!(b.env, [("ANDROID_ASSETS".into(), "/system/app".into())]);
    }

    #[test]
    fn gles3_only_for_guests_that_know_it() {
        let mut rom = Rom::legacy();
        let o = Options {
            gpu: true,
            gles3: true,
            ..Options::default()
        };
        assert!(!rom.boot(o).unwrap().cmdline.contains("opengles"));
        rom.android_api = 28;
        let line = rom.boot(o).unwrap().cmdline;
        assert!(line.contains(" qemu.opengles.version=196608"));
        assert!(line.contains(" androidboot.opengles.version=196608"));
        let o = Options { gles3: false, ..o };
        assert!(!rom.boot(o).unwrap().cmdline.contains("opengles"));
    }

    #[test]
    fn without_goldfish_no_emulator_gles() {
        let mut rom = Rom::legacy();
        rom.profile.clear();
        rom.boot_props.remove("ro.kernel.qemu");
        rom.boot_props.insert("ro.hardware".into(), "nbox".into());
        let b = rom
            .boot(Options {
                gpu: true,
                ..Options::default()
            })
            .unwrap();
        assert_eq!(b.bits, 0);
        assert_eq!(
            b.cmdline,
            "androidboot.hardware=nbox androidboot.selinux=permissive\n"
        );
        assert_eq!(b.hardware, "nbox");
    }

    #[test]
    fn profiles_this_runtime_lacks_are_refused() {
        for (name, ok) in [
            ("goldfish", true),
            ("hwbinder", true),
            ("legacy-alarm", false),
            ("legacy-logger", true),
            ("anon-copy", false),
            ("trace", false),
        ] {
            let mut rom = Rom::legacy();
            rom.profile = vec![name.into()];
            assert_eq!(rom.check().is_ok(), ok, "{name}");
            if !ok {
                assert!(rom.check().unwrap_err().contains("newer Nestbox"), "{name}");
            }
        }
        let mut rom = Rom::legacy();
        rom.profile.push("treble".into());
        assert!(rom.check().unwrap_err().contains("unknown profile"));
    }

    #[test]
    fn bad_boot_props_and_env_are_refused() {
        let bad_props = [
            ("ro.boot.selinux", "enforcing"),
            ("ro.boot.nestbox.su", "1"),
            ("ro.kernel.qemu.gles", "1"),
            ("ro.hardware", "two words"),
            ("ro.hardware", "line\nbreak"),
            ("ro.with space", "1"),
            ("", "1"),
            ("ro.a.name.longer.than.thirty.one", "1"),
        ];
        for (k, v) in bad_props {
            let mut rom = Rom::legacy();
            rom.boot_props.insert(k.into(), v.into());
            assert!(rom.check().is_err(), "{k}={v:?}");
        }
        // Android 8 has no 31-byte limit.
        let mut rom = Rom::legacy();
        rom.android_api = 28;
        rom.boot_props
            .insert("ro.a.name.longer.than.thirty.one".into(), "1".into());
        assert!(rom.check().is_ok());
        assert_eq!(rom.boot(Options::default()).unwrap().path, PATH_8);
        for k in ["PATH", "TERM", "1X", "A-B", ""] {
            let mut rom = Rom::legacy();
            rom.env.insert(k.into(), "x".into());
            assert!(rom.check().is_err(), "{k}");
        }
    }

    #[test]
    fn android_12_is_told_it_is_the_emulator() {
        let word = |rom: &Rom| {
            rom.boot(Options::default())
                .unwrap()
                .cmdline
                .split_whitespace()
                .filter(|w| w.starts_with("androidboot.qemu="))
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let mut rom = Rom::legacy();
        rom.android_api = 30;
        assert!(word(&rom).is_empty());
        rom.android_api = 31;
        assert_eq!(word(&rom), ["androidboot.qemu=1"]);
        let line = rom.boot(Options::default()).unwrap().cmdline;
        assert!(line.contains(" androidboot.logcat=-bkernel"));
        // The ROM's own value stays.
        rom.boot_props.insert("ro.boot.qemu".into(), "0".into());
        assert_eq!(word(&rom), ["androidboot.qemu=0"]);
    }

    #[test]
    fn a_container_copy_parses() {
        let rom = Rom::parse(include_bytes!("../fixtures/rom.json")).unwrap();
        assert_eq!(rom, manifest(include_bytes!("../fixtures/rom.json")));
        assert!(Rom::parse(br#"{"android_api": 25, "profile": ["anon-copy"]}"#).is_err());
        assert!(Rom::parse(b"{}").is_err());
    }

    #[test]
    fn import_refuses_what_cannot_boot() {
        use crate::rompkg::{ImportError, parse_manifest};
        let ok = include_str!("../fixtures/manifest-nbox-7-1-arm64.json");
        assert!(parse_manifest(ok.as_bytes()).is_ok());
        for (from, to) in [
            ("\"goldfish\"", "\"legacy-alarm\""),
            ("\"goldfish\"", "\"treble\""),
            ("\"ro.hardware\"", "\"ro.boot.selinux\""),
        ] {
            let bad = ok.replace(from, to);
            assert!(
                matches!(
                    parse_manifest(bad.as_bytes()),
                    Err(ImportError::Unsupported(_))
                ),
                "{to}"
            );
        }
    }
}

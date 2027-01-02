# Releases

Status: card R8, done 2026-11-28. The first release, 0.1.0, was made with
the pipeline below and published at
`github.com/BrainCluster/nestbox/releases/tag/v0.1.0` (section 8). 0.7.8 (2027-01-02) carries the same nine ROM builds as 0.7.7 (`guest/` did not change). 0.7.7 (2027-01-02) adds Nestbox's Android 15 ROM, built that day from its tag's `guest/`, and carries the same eight other ROM builds as 0.7.6; `guest/` at its tag has a sensor patch (`sensoroff.py`) that the Android 11 to 14 ROMs do not have yet. 0.7.6 (2027-01-02) carries the same eight ROM builds as 0.7.5 (`guest/` did not change). 0.7.5 (2027-01-01) carries the same eight ROM builds as 0.7.4 (`guest/` did not change). 0.7.4 (2027-01-01) adds Nestbox's Android 14 ROM, built on 2027-01-01 from its tag's `guest/`, and carries the same seven other ROM builds as 0.7.3 (their sources are unchanged in effect). 0.7.3 (2027-01-01) carries the same seven ROM builds as 0.7.2 (`guest/` did not change). 0.7.2 (2027-01-01) was made a pre-release on the day it came out: new Android 11 to 13 guests never finished their first boot (syscalls.md, `adbd`). It carries new builds of the Android 9, 12 and 13 ROMs, made on 2026-12-31 from `guest/` at b17097e or just before it, and the same 4.4, 5.1, 7.1 and 11 builds as 0.7.1; `guest/` at its tag has two patches (`pendingsurface.py`, `satellites.py`) that no ROM has yet: `nb-run` makes the same changes at boot. 0.7.1 (2026-12-30) carries new builds of the Android 9, 11, 12 and 13 ROMs from its tag's `guest/`, and the same 4.4, 5.1 and 7.1 builds as 0.7.0. 0.7.0 (2026-12-29) carries new builds of all seven ROMs, made on 2026-12-28 and 2026-12-29 from its tag's `guest/`. 0.6.5 (2026-12-28) carries the same seven ROM builds as 0.6.4; `guest/` at its tag has two sound patches (`frameworks_av`, `frameworks_wilhelm`) that they do not have yet. 0.6.4 (2026-12-27) carries the same seven ROM builds as 0.6.3 (`guest/` did not change). 0.6.3 (2026-12-26) carries new builds of the Android 5.1, 7.1, 9, 12 and 13 ROMs from its tag's `guest/`, and the same 4.4 and 11 builds as 0.6.2. 0.6.2 (2026-12-26) carries the same seven ROM builds as 0.6.1 (`guest/` did not change). 0.6.1 (2026-12-26) carries the same seven ROM builds as 0.6.0 (`guest/` did not change). 0.6.0 (2026-12-25) carries new builds of the Android 4.4, 5.1 and 7.1 ROMs from its tag's `guest/`, and the same 9, 11, 12 and 13 builds as 0.5.0. 0.5.0 (2026-12-22) carries the same seven ROM builds as 0.4.2 (`guest/` did not change). 0.4.2 (2026-12-20) carries the same seven ROM builds as 0.4.1 (`guest/` did not change). 0.4.1 (2026-12-19) carries the same seven ROM builds as 0.4.0 (`guest/` did not change). 0.4.0 (2026-12-17) carries the same seven ROM builds as 0.3.0 (`guest/` did not change). 0.3.0 (2026-12-15) carries a rebuilt Android 4.4 ROM (`gralloc44.py`, built from `guest/` as at its tag) and the same other six ROM builds as 0.2.3. 0.2.2 (2026-12-11) adds Nestbox's Android 11, 12 and 13 ROMs, built from its tag's `guest/` (rom-build.md section 11), and carries the same four older ROM builds as 0.2.0 (their sources are unchanged in effect: `guest/`'s changes apply to Android 10 and later). 0.2.1 (2026-12-11) carries the same four ROM builds as 0.2.0 (`guest/` did not change). 0.2.0 (2026-12-08) carries all four of Nestbox's ROMs, rebuilt from its
tag's `guest/` on one pod (`build/pod-all.sh`, 1 h 40 min). Code: `tools/nb.py release`,
`.github/workflows/release.yml`, `app/.../Updates.kt`,
`runtime/nb-supervisor/src/rompkg.rs` (ROM updates).

## 1. What a release is

A GitHub release `v<version>` with:

| File | What |
|---|---|
| `nestbox-<version>.apk` | the app, signed with the release key (section 3) |
| `nbox-7-1-arm64.nbrom` | Nestbox's own ROM (rom-build.md section 5), signed with the ROM key |
| `nbox-7-1-arm64.json` | that ROM's manifest, the same bytes as inside the package: the app's update check reads it instead of the 290 MB package |
| `nbox-4-4-arm.nbrom`, `nbox-5-1-arm64.nbrom`, `nbox-9-arm64.nbrom` (from 0.2.0), `nbox-11-arm64.nbrom`, `nbox-12-arm64.nbrom`, `nbox-13-arm64.nbrom` (from 0.2.2), `nbox-14-arm64.nbrom` (from 0.7.4), `nbox-15-arm64.nbrom` (from 0.7.7) and their `.json` | Nestbox's other ROMs ( `RELEASE_EXTRA_ROMS` in `nb.py`), each built from the tagged commit's `guest/`; listed on the Systems tab for download (`RomCatalog.kt`, section 6), or installed with **Import ROM…** or **Download ROM…** and their address |
| `SHA256SUMS` | checksums of all of them |

The ROM's file name has no version, so that
`releases/latest/download/nbox-7-1-arm64.nbrom` always finds the newest one:
the app's **Download ROM…** starts with that address. The release notes
(`build/release/<version>/NOTES.md`) start with `docs/releases/<version>.md`
(what changed, for the people who update) and give both signing
fingerprints, the commit, and the AOSP tag and fingerprint each ROM was
built from (the source of its GPL parts: AOSP at that tag plus `guest/` at
that commit).

## 2. Versions

- **App:** `versionName` is `MAJOR.MINOR.PATCH` and `versionCode` is
  `MAJOR * 10000 + MINOR * 100 + PATCH` (0.1.0 is 100), both written in
  `app/build.gradle.kts`, where F-Droid reads them; `nb.py release`
  refuses a version whose code does not follow. The tag is `v<versionName>`.
  0.1.0 is the first public release (M6).
- **ROM:** `build.version` in `rom.json` is the build's time in UTC,
  `YYYY.MM.DD.HHMM` (`nb.py rom pack --from-build`; ROMs packed before
  2026-11-28 have the day only, which compares earlier). The importer
  compares them number by number.
- `min_app_version` in a ROM is the ROM format the runtime reads
  (`rompkg::APP_VERSION`, 1), not the app's `versionCode`.

## 3. Keys

All secret halves are in the maintainer's `~/.nestbox/`, never in the
repository, on the build machine or in CI:

| Key | Secret | Public | Signs |
|---|---|---|---|
| APK release key | `apk-release.p12` (PKCS#12, RSA 4096, alias `nestbox`, valid until 2057) with its password in `apk-release.pass` | certificate SHA-256 in `keys/apk-signing.sha256`: `d77b9080 8cef7120 4e1a7a2d 19588e32 593fece0 971d82d0 b512bc7d 6c182a43` | the APK (v2 and v3 schemes) |
| ROM key | `rom-signing.key` | `keys/rom-signing.pub` | ROM manifests (container-layout.md section 3.0) |

Both must be backed up somewhere safe; the maintainer keeps a copy of all
three files off the PC. Without the APK key, a new release
cannot update an installed app: Android refuses an APK with another
signature, and users would have to uninstall, losing their virtual phones.

NestboxNet, the network agent the app carries for Google's images
(network.md section 6), is signed with a key that is published on purpose,
`guest-net/nestboxnet-public.p12` (password `nestboxnet`): Android 7 asks
nothing of a privileged system app's signature, and a fixed key keeps the
app's build reproducible (section 5). Nestbox's own ROM builds NestboxNet
in, with the ROM's platform key. For Android 11 and later guests the app
carries a second build signed with AOSP's public test platform key,
`guest-net/aosp-platform-test.p12` (password `android`), converted from
AOSP's `build/target/product/security/platform.pk8` and `.x509.pem`:
registering a network needs a signature permission there (network.md
section 6). That key is AOSP's published test key, not a secret. NestboxLocation
(`guest-location/`, gps.md section 5) is signed with it too.

## 4. Making a release

```
# 1. the ROM (rom-build.md section 5), on the PC:
python tools/nb.py rom pack --from-build build/nbox
# 2. the version in app/build.gradle.kts, committed; then
python tools/nb.py release tag 0.1.0          # local annotated tag v0.1.0
git push origin main v0.1.0
# 3. CI (release.yml) builds the unsigned APK into a draft release v0.1.0
# 4. on the PC, with the GitHub CLI logged in and on PATH:
python tools/nb.py release finish 0.1.0 --publish
```

Push `main` first and wait until CI passes before you push the tag: the
release is built from the tagged commit.

Before the tag, make a **new** virtual phone from every ROM the release
carries, with the release's code: `nb.py instrument --class
org.nestbox.app.VmJobsTest --arg rom_id=<id>` does it and checks that
Android stays up. 0.7.2 was
tested only in guests that were set up already, and new ones crashed in
their first boot.

`release finish` downloads CI's `nestbox-<version>-unsigned.apk` from the
draft, signs it with `apksigner` (`--alignment-preserved`, v2 and v3), checks
the certificate against `keys/apk-signing.sha256` and that the signed APK is
the unsigned one byte for byte plus the signing block, checks the ROM
package's signature with `keys/rom-signing.pub`, writes the checksums and
notes into `build/release/<version>/`, uploads them, removes the unsigned
APK from the release and publishes it. Without `--publish` it stops after
writing the files; `--apk` takes a local unsigned APK instead of CI's.

Publishing starts `release.yml` again, which builds the APK from the tag a
second time and runs `nb.py release verify` against the published APK.

The CI build is the release because only a Linux build can be repeated by
others (section 5). CI never sees a key: what it produces is unsigned, and
the PC adds only a signature, which `finish` checks.

## 5. Reproducible builds

The APK is the same, byte for byte, whoever builds it from the same commit
with the same tools; only the signature differs. This is what F-Droid
checks before it ships the developer's signed APK.

Fixed tools (`release.yml`, `ci.yml`): Rust 1.100.0
(`runtime/rust-toolchain.toml`), cargo-ndk 4.1.2, NDK 29.0.14206865,
build-tools 36.0.0, CMake 3.31.6, JDK 17, the Gradle and plugin versions
the repository pins; Ubuntu 24.04. ANGLE is built from its pinned revision
(`ANGLE_COMMIT` in `tools/nb.py`) with the Chromium toolchain
(`depot_tools`, pinned to `f16280dcfa3b87960a46ddd57f019f0f6a66c683` and
`DEPOT_TOOLS_UPDATE=0`); its Android build runs on Linux only. `ci.yml`
caches `build/angle-arm64` under a key made from `ANGLE_COMMIT` and the
GN arguments (`nb.angle_cache_key`), so another commit or argument set
builds from source; `release.yml` has no cache.

What the build does for it:

- Rust: `--remap-path-prefix` writes the checkout as `/nestbox` and Cargo's
  home as `/cargo` into the programs' panic messages (`nb.py`'s
  `rust_flags`, which repeat `runtime/.cargo/config.toml`'s page size flag,
  since one replaces the other).
- The GPU renderer: `-ffile-prefix-map` for the source, build and NDK
  folders (`renderer/CMakeLists.txt`).
- AGP's dependency list is not put in the APK (`dependenciesInfo`): it is
  encrypted for Google Play with a random key, so every build differed.
- NestboxNet has the fixed public key above; with the debug key, every
  machine's build differed.
- `release build` runs without Gradle's build cache.

Checked 2026-11-28: two checkouts at different paths on the PC build the
same APK (SHA-256 `51fee79a…`), and `release verify` confirms the signed
APK against the other checkout's build. Before the remaps and the two
fixes, NestboxNet's signing block was the only difference.

Windows and Linux builds differ: Rust writes source paths with the
system's separator, so panic messages read `\src\…` on Windows. That is
why the release APK comes from CI's Linux build; a Windows build is fine
for development.

### 5.1 F-Droid

A draft of the metadata (`metadata/org.nestbox.app.yml` in fdroiddata), for
when the first release is out:

```yaml
Categories: [System]
License: GPL-3.0-only
SourceCode: https://github.com/BrainCluster/nestbox
IssueTracker: https://github.com/BrainCluster/nestbox/issues
AutoName: Nestbox

RepoType: git
Repo: https://github.com/BrainCluster/nestbox.git
Binaries: https://github.com/BrainCluster/nestbox/releases/download/v%v/nestbox-%v.apk

Builds:
  - versionName: 0.1.0
    versionCode: 100
    commit: v0.1.0
    subdir: app
    sudo:
      - apt-get update
      - apt-get install -y python3
    gradle:
      - yes
    scanignore:
      - guest-net/nestboxnet-public.p12
      - guest-net/aosp-platform-test.p12
    prebuild:
      - curl -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain 1.100.0 --target aarch64-linux-android,armv7-linux-androideabi
      - $HOME/.cargo/bin/cargo install cargo-ndk --version 4.1.2 --locked
    build:
      - PATH=$HOME/.cargo/bin:$PATH python3 ../tools/nb.py build --no-apk
    ndk: 29.0.14206865

AllowedAPKSigningKeys: d77b90808cef71204e1a7a2d19588e32593fece0971d82d0b512bc7d6c182a43

AutoUpdateMode: Version
UpdateCheckMode: Tags ^v[0-9.]+$
CurrentVersion: 0.1.0
CurrentVersionCode: 100
```

`Binaries` with `AllowedAPKSigningKeys` makes F-Droid compare its build with
the published APK and ship ours. Things its reviewers will ask about:

- the APK carries native executables named `lib*.so`, which Android runs
  from `nativeLibraryDir` (they are built from `runtime/` in the same
  build);
- `assets/guest/NestboxNet.apk`, `assets/guest/NestboxNet-platform.apk`,
  `assets/guest/NestboxDisplay.apk` and `assets/guest/NestboxLocation.apk`
  are built from `guest-net/`, `guest-display/` and `guest-location/` in the
  same build (signed with the published keys
  below);
- `guest-net/nestboxnet-public.p12` and `guest-net/aosp-platform-test.p12`
  are binary files, keys published on purpose (section 3);
- the app's only network use is what the user starts: downloading a ROM,
  and the update check (section 6). The ROM is free software built from
  AOSP with the changes in `guest/`.

Obtainium needs nothing: it reads GitHub releases and picks
`nestbox-*.apk`.

## 6. The app online

The app goes online by itself only for the update check when it is opened
(from 0.7.3, the maintainer's decision of 2027-01-01); everything else the user
asks for (docs/PLAN.md: no telemetry):

- **Get** next to a system in the Systems tab's Download list
  (`RomCatalog.kt`): the release's ROMs, each at
  `https://github.com/BrainCluster/nestbox/releases/latest/download/<id>.nbrom`.
  The list, with each package's rough size, is in the app; a ROM added to
  `RELEASE_EXTRA_ROMS` must be added there too. An installed ROM is shown
  as installed; a later build of it is offered under **Installed** (below).
- **Download ROM…** on the Systems tab, for other ROMs. The address starts as
  `https://github.com/BrainCluster/nestbox/releases/latest/download/nbox-7-1-arm64.nbrom`
  and can be changed to any https address; the importer checks the
  signature and checksum (container-layout.md section 3.0.1).
- **Check for updates** in the home screen's menu and beside **Installed**
  on the Systems tab (`Updates.kt`). It asks
  `api.github.com/repos/BrainCluster/nestbox/releases/latest`, and then for
  the manifest (`<id>.json`) of each installed ROM the release carries, not
  of the others. It compares the tag with the app's version and each
  manifest's `build.version` with the installed ROM's, and says what it
  found. A newer app is installed with **Update** (section 6.1); the release
  page is a button beside it. Installed ROMs with a later build get an
  **Update** button on the Systems tab, whose icon shows how many there
  are; it downloads the release's package, which replaces the installed
  build (section 7). The builds found are kept in the app, so the buttons
  stay until the ROM is updated. ROMs the importer would not replace
  (unsigned, or without a build version) get none. Nothing else is sent.
- **Check when Nestbox opens** in the same menu, on by default: the same
  check when the app is opened, at most every 15 minutes. A newer app is
  offered on a card on the home screen, newer ROMs by the Systems tab's
  number; without a connection nothing is said.

### 6.1 The app's own update

**Update** in the dialog (`AppUpdate.kt`) downloads `nestbox-<version>.apk`
into the app's cache and hands it to Android's `PackageInstaller`:

1. The address must be in this project's releases, and the size and SHA-256
   must be the ones GitHub's answer gives for the file (`size`, `digest`).
   A release without them has no **Update**, only its page.
2. The APK must be this app, signed with the key of the installed one, and
   newer. Android refuses anything else too, but only after the phones were
   stopped. So a copy someone else signed (a debug build, another shop's)
   says that it cannot be updated from here.
3. The virtual phones that run are stopped as with **Stop**: Android kills
   the processes of an app it replaces. If one does not stop in a minute,
   the update is given up.
4. Android asks the user, the first time also whether Nestbox may install
   apps (`REQUEST_INSTALL_PACKAGES`). Nestbox closes; the phones and ROMs
   stay, as with any update.

**Cancel** works until the user has answered Android. The download runs
while the app is open and starts from the beginning after a failure.

## 7. ROM updates

`rom import` keeps an installed ROM, except that a newer build of it
replaces it: same id, the installed one and the package both signed by the
project key, and the package's `build.version` later (`rompkg::replaces`).
The new build is unpacked beside the old one as usual. The old one is then
moved aside to `roms/.old-<id>`, the new one renamed into place, and the old
one deleted. A failure in between puts the old one back. An unsigned ROM,
a ROM without a build version (the development image), the same build, or
an older one gives "already installed", as before. Virtual phones made
from the old build keep their own copy of its system and are not changed.

Tested 2026-11-28 on the phone: `nb.py rom test` with the R7 ROM
(2026.11.27.2206) over the installed R3 build (2026.11.27). `RomImportTest`
checks the update and `VmJobsTest` boots a phone from the new build; both
pass, with no folder left over. Unit tests: `rompkg`'s
`a_newer_build_replaces_the_installed_one` (fixtures signed with a test
key, `fixtures/update-rom.pub`).

## 8. Tests

| What | Result 2026-11-28 |
|---|---|
| `release build` twice, two checkouts | the same APK |
| `release finish --apk …` (no publishing) | signed, the certificate matches, the APK is the build plus a signature, the ROM's signature verifies |
| `release verify --unsigned <other checkout> --signed <finish's APK>` | reproduced |
| `UpdatesTest` (unit) | 3/3 |
| `HomeScreenTest` (on the phone) | 10/10, with the update dialog and the download address |
| `AppUpdateTest` (on the phone, 2027-01-01) | 3/3: damaged, cancelled, wrong APKs |
| `AppUpdateInstallTest` (by hand, a copy with its own id, 2027-01-01) | 0.7.0 to 0.7.2 with a running Android 4.4: it stops in 4 s, Android asks, the phone is kept and starts again; **Cancel** leaves everything |
| `UpdatesCheckTest` (on the phone, against GitHub) | passes: "no release yet" |
| `rom test` (an update) | passes |
| `guest test m5` on Google's image, NestboxNet with its new key | 10/10 |
| 0.1.0: `release.yml` on the tag, then `release finish 0.1.0 --publish` | the draft was built on CI and signed on the PC (it is CI's build plus a signature), and the ROM verifies |
| 0.1.0: `release.yml` after publishing | "reproduced": CI's second build from the tag equals the published APK, apart from the signature |
| 0.1.0: the `releases/latest/download/` addresses | serve the published manifest, whose checksum matches `SHA256SUMS` |

The first CI run on GitHub failed because `gradlew` and the other scripts
had been committed from Windows without the executable bit. They are fixed
in `debc801`, which is the commit `v0.1.0` tags.

Not yet run: installing the release APK on the test phone. The test phone has the
debug build, signed with another key, so the release APK would install
only after uninstalling the app, which deletes its virtual phones.

# GPS

Status: simulated GPS, 2026-12-27; host GPS, 2026-12-28 (device mapping,
issue #12).
Code: `runtime/nb-supervisor/src/gps.rs` (the sentences, host listener),
`gfpipe.rs` (`qemud:gps`), `broker.rs`, `nb-run` (`--gps`, `--gps-host`),
`runtime/nb-abi/src/devipc.rs` (`GPS_SOCK`, `gps::Fix`),
`app/.../Library.kt`, `SettingsScreen.kt`, `SettingsActivity.kt`,
`VmService.kt`, `LocationBridge.kt`.

## 1. Path

```
guest app -> GNSS HAL -> /dev/goldfish_pipe "qemud:gps" -> supervisor (gfpipe.rs -> gps.rs)
phone LocationManager -> LocationBridge -> run/gps -> supervisor (HostListener) -> gps.rs
```

The guest's GNSS HAL reads the emulator's `qemud:gps` pipe. Until this
change Nestbox held those connections open and never answered them
(`syscalls.md`): a guest that asked for a fix got none, and the HAL's
state thread in system_server must not see end of file (it rereads at once
and uses a whole core). With a GPS mode the supervisor writes NMEA 0183
sentences to the pipe once a second instead.

The guest's own HAL parses them; Nestbox changes no ROM for this:

- **Android 4.4 to 10**: `device/generic/goldfish/gps/gps_qemu.c`
  (`gps.goldfish`/`gps.ranchu`). It tokenizes `$GPGGA` and `$GPRMC` by
  commas and reads latitude, longitude, altitude, time, speed and course.
  It ignores HDOP and reports its own accuracy (20 m). The date in
  `$GPRMC` is used for the fix's UTC time. It reports a fix for **every**
  sentence it parses: sent both, apps get two fixes a second, the
  `$GPRMC` one without an altitude (`hasAltitude()` is false). So below
  API 30 the supervisor sends `$GPGGA` only: one fix a second, always
  with the altitude. Tested on Android 9, 7.1, 5.1 and 4.4.
- **Android 11, 12 and 13** (API 30 and later): `device/generic/goldfish/gnss/gnss_hw_conn.cpp`
  and `gnss_hw_listener.cpp` (`android.hardware.gnss@2.0-service.ranchu`).
  `GnssHwConn` reads the same pipe. `parseGPRMC` is an `sscanf` of
  `%06d,%c,%d.%n%d%n,%c,%d.%n%d%n,%c,%lf,%lf,%d,%lf,%c*` with 13
  conversions, and `parseGPGGA` starts `%06d,%d.%n%d%n,%c,...`.
  Two things this parser needs (both found while testing on Android 13;
  the other versions have the same format strings):
  - the time must be six digits followed by a comma, with **no decimal
    point** (`120000`, not `120000.00`); `%06d` stops at the point and the
    next conversion fails;
  - `$GPRMC` must include the **magnetic variation** field (`0.0,W`), or
    the 13th conversion never happens.
  With both, every sentence parses (no `failed to parse an NMEA message`
  in logcat) and a location arrives; these HALs need `$GPRMC` as well
  (with `$GPGGA` alone they report no fix), so from API 30 on the
  supervisor sends both. The HAL reports horizontal accuracy 5 m and
  vertical 0.5 m on these versions, whatever the sentence says.
  The HAL only consumes sentences while its session is running (a guest app
  has asked for location); the supervisor sends them once a second
  regardless, and the pipe's buffer holds the few that arrive before then.

In host mode the app's `LocationBridge` (in the `:vm` process) listens to the
phone's `LocationManager` while the guest runs. Each new location is a
40-byte packet on the container's `run/gps` socket (`SOCK_SEQPACKET`):
latitude, longitude, altitude, speed (m/s) and bearing as little-endian
`f64` (`nb_abi::devipc::gps::Fix`; the last two since 2027-01-01). The supervisor's `HostListener` reads it in
its epoll loop and keeps the latest fix in a shared `Host`; the thread
answering the guest's `qemud:gps` uses the latest fix for each sentence.
Before the phone has sent one nothing is sent. A new app connection
replaces the old, and the last fix stays if the app's connection goes
away.

## 2. Settings

Per virtual phone in `container.json` under `settings` (`settings-logs.md`):

| Key | Default | Meaning |
|---|---|---|
| `gps` | `off` | `off`: no position (as before); `simulated`: answer the guest's GNSS HAL with the position below; `host`: answer with this phone's location (2.1). Unknown values read as `off`. |
| `gpsLat` | 39.9042 | latitude in degrees, -90 to 90 (south negative) |
| `gpsLng` | 116.4074 | longitude in degrees, -180 to 180 (west negative) |
| `gpsAlt` | 43.5 | altitude in metres, -1000 to 20000 |

A value out of range or not a number reads as the default. The Settings
screen has a **Location** section: the radio choices *Use the phone's
location* (host), *Simulated GPS* and *No GPS*, and when simulated,
Latitude, Longitude and Altitude (m) fields. `gps` is a mode string, not an
older boolean: a container without the key reads as `off`, and
`true`/`false` also read as `off` (there is no earlier GPS setting to
keep).

`VmService` passes `--gps LAT,LNG,ALT` to `nb-run` when the mode is
`simulated`, `--gps-host` when it is `host` and Nestbox may use location
(2.1); `off` passes nothing. The choice takes effect at the virtual
phone's next start (the sentences come from the supervisor's boot
arguments).

### 2.1 Host GPS

- The default stays `off`: handing the phone's location to every app in the
  guest is the user's choice, like the microphone.
- Saving `host` in Settings without the permission makes Android ask for
  `ACCESS_FINE_LOCATION` and `ACCESS_COARSE_LOCATION`, as the microphone
  toggle asks for `RECORD_AUDIO`. If both are refused the setting is saved
  as `off` with a notice. Fine or coarse granted is enough
  (`Vm.mayLocate`); Android 12 and later may give only approximate
  location.
- While a host-mode guest runs, `VmService` asks for the location
  foreground-service type (`goForeground(location = true)`):
  `FOREGROUND_SERVICE_LOCATION` in the manifest, and
  `foregroundServiceType="specialUse|microphone|location"` on the three
  `VmService` slots. If Android refuses the location type (for example the
  service was not started from the foreground), host GPS is not started
  and the guest gets no position; the microphone type is unaffected.
- `LocationBridge` asks `LocationManager` for updates at 1000 ms from
  every provider the phone has, whether or not location is currently on,
  so turning location on later delivers fixes without a restart. On
  Android 12 and later it uses only the phone's fused provider when that
  provider is there. Otherwise it compares a fix with the one before by
  age and accuracy (Android's two-minute, accuracy and provider rule,
  `isBetterLocation`) and keeps only the better one: a coarse network fix
  does not replace a good GPS fix, and an old last known location does
  not replace a newer one.
- Each enabled provider's last known location is a candidate at the start
  (a disabled one's old fix is not sent while location is off). The best
  fix so far is kept in the bridge and sent as soon as the
  supervisor's `run/gps` socket exists, and again whenever it reconnects;
  it used to be sent only to the socket that happened to exist already.
  Altitude is 0 when the location has none. It retries until the socket
  exists, reconnects if it goes away, and stops when the guest stops
  (`disconnectAll`). The Android 10 `LocationListener` methods
  `onProviderEnabled`, `onProviderDisabled` and `onStatusChanged` are
  overridden too: before API 30 the interface had no default bodies for
  them and the first provider change crashed the `:vm` process.
  `onProviderEnabled` calls `listen()` again: on the Samsung a fused
  request registered while location was off was not resumed when
  location was turned on later (the client became permitted but no fix
  arrived) until it was requested again.
- There is no position while the phone's location setting is off, no
  provider has delivered a fix, or the permission was refused: the
  `qemud:gps` pipe is held open with no sentences, as with `off`. A fix
  arriving later is sent without starting the guest again. Without a fix
  the `qemud:gps` thread also notices when the guest closes its end
  (`peer_closed`), so it does not keep the descriptor and the thread for
  ever.

## 3. Sentences

`gps.rs` builds its sentences per reading from the fix and the phone's UTC
time (`CLOCK_REALTIME`, read at each reading). From API 30 on there are two:

```
$GPGGA,hhmmss,ddmm.mmmm,N,dddmm.mmmm,E,1,08,0.9,43.5,M,0.0,M,,*4C
$GPRMC,hhmmss,A,ddmm.mmmm,N,dddmm.mmmm,E,0.0,0.0,ddmmyy,0.0,W*6B
```

- Coordinates are NMEA degrees and minutes (`3954.2520` is 39 degrees 54.2520
  minutes), latitude with two degree digits and longitude with three,
  `N`/`S` and `E`/`W` from the sign.
- `$GPGGA`: fix quality 1, 8 satellites, HDOP 0.9, altitude in metres (`M`),
  geoid separation `0.0,M`, no DGPS fields. Altitude is kept to one decimal.
- `$GPRMC`: status `A`, speed in knots and course (0 for a simulated
  position; in host mode the phone's, until it has sent nothing for 10 s), date
  `ddmmyy`, variation `0.0,W`.
- Each sentence ends `*XX` with the XOR checksum of the bytes between `$`
  and `*`, then CR LF.

Below API 30 only the `$GPGGA` sentence is sent (section 1). `nb-run`
passes the guest's API level (`rom.android_api`) along with the fix. In
host mode each reading uses the phone's latest fix (and its altitude, or 0
when it has none); the UTC time still comes from the phone's clock. The simulated position's fields stay saved but
are not used.

`gps.rs` has unit tests for the checksums (including a documented example),
the Beijing default, the southern and western hemispheres, leading zeros of
single-digit degrees, the `%06d` time and the variation field, altitude, the
API level's choice of sentences, what `--gps` accepts and rejects, and the
host fix being empty until the phone sends one. `nb-abi` round-trips the
40-byte host fix packet.

## 4. Verification

### Simulated (Redmi K70 Ultra, Android 16 host, Android 13 guest `1236`, 2026-12-27)

- Unit tests: `gps.rs` 12 tests pass (run standalone with `rustc --test` on
  Windows; the supervisor's other tests need a Unix target). `LibraryTest`
  covers the defaults, round-trip and validation of the settings; 100 unit
  tests in 16 suites, 0 failures. `nb-abi` tests pass, including the host
  fix packet.
- Android builds: `cargo ndk -t arm64-v8a -t armeabi-v7a --platform 29 build
  --release -p nb-supervisor`; `cargo clippy -p nb-supervisor --target
  aarch64-linux-android --all-targets -- -D warnings` clean.
- On the phone, `gps = simulated`, `39.9042, 116.4074, 43.5`: the supervisor's
  command line has `--gps 39.9042,116.4074,43.5`. After launching a map app
  inside the guest, `dumpsys location` shows the GPS provider:
  `Location[gps 39.904200,116.407400 hAcc=5.0 alt=43.5 vel=0.0 ...]`.
- With `-33.8688, -151.2093, 58`: `Location[gps -33.868800,-151.209300 ...
  alt=58.0 ...]`, so the southern/western signs and altitude follow the
  settings. No `failed to parse an NMEA message` in the guest's logcat.
- With `gps = off`: no `--gps` on the command line; the GPS provider stays
  `last location=null` and no `Location[gps ...]` appears; the app runs.

### Host (Samsung SM-F926N, Android 14 host, Android 13 guest `gps-13`, 2026-12-28)

- In the GPS 13 settings screen, choosing *Use the phone's location* and
  tapping Save with the permission not granted opened Android's location
  dialog (exact / approximate location; while using the app / only this
  time / don't allow). After *exact location* and *while using the app*,
  the setting was saved as `host` and the next start's command line has
  `--gps-host`, with `run/gps` in the container's `run` directory. Logcat
  shows the app's location requests (`org.nestbox.app ... _FINE_fg_svc_true_foreground`),
  so the location foreground-service type was accepted.
- The phone's fused last location was `22.638372,114.050330 hAcc=100.0
  alt=116.4`. `GpsProbe` in the guest (uid 1000, asking for `gps` updates
  for 20 s) got 17 fixes: `lat=22.638401666666667 lon=114.05033666666667
  alt=58.5 ... acc=5.0`, then later fixes with `alt=116.9` as the phone's
  location changed. The coordinate is the phone's (to the four-decimal
  minute an NMEA sentence carries), not the simulated 39.9042,116.4074.
- Switching `gps-13` back to `simulated` in Settings got
  `lat=39.9042 lon=116.4074 alt=43.5` again, so the simulated mode is
  unaffected. `--gps-host` needs the collected permission: after `pm
  revoke` of both location permissions, no `--gps-host` is passed.

### Review fixes (2026-12-28)

- `LocationBridgeTest` (app unit tests, 8 tests): the provider choice (API
  31 with a fused provider, before API 31 or without one) and the
  age/accuracy comparison (older, newer, more/less accurate, same or
  other provider).
- `gps::tests`: 13 pass, including `a_closed_guest_is_seen_without_a_fix`
  (a socketpair with the guest's end closed while no fix has ever been
  sent). Run in a Linux Docker container with the Rust toolchain;
  `cargo clippy -p nb-supervisor --target aarch64-linux-android
  --all-targets -- -D warnings` is clean.
- On the Samsung SM-F926N (Android 14), with this build: `gps-13` in
  host mode got 16 fixes in 20 s at `22.638371,114.050342 alt=116.9`
  (the phone's fused last location). With the phone's location off at
  the start, GpsProbe got no fix in 12 s; turning location on afterwards,
  without restarting the guest, gave 17 fixes in the next 20 s. Logcat:
  `listening to location providers: [fused]`, then `location provider
  enabled: fused` and a new listen.

## 5. The "network" provider (2027-01-01)

Plain Android has no "network" location provider: Google's services bring it
on phones. Apps ask for it all the same. `requestLocationUpdates("network",
...)` throws without one, which closed two of the old games tested, and other
apps wait for its position only.

**NestboxLocation** (`guest-location/`, `org.nestbox.guest.location`) is that
provider in the guest. It asks the GPS for positions while somebody asks it,
and reports them as its own: the simulated position or the phone's, which in
host mode already comes from the phone's networks too. Without a GPS mode it
exists and reports nothing. `GuestFiles.kt` copies it to `/system/priv-app`
before every boot, so it needs no ROM change: into a folder of its own, but on
Android 4.4, which does not look into folders there, beside the other APKs.

- `LocationManagerService` binds the service with the action
  `com.android.location.service.v3.NetworkLocationProvider` at boot, the same
  from Android 4.4 to 13. Up to Android 10 the app must have the signature of
  AOSP's fused provider, the platform's; so it is signed with AOSP's public
  test platform key, and only copied to ROMs with `test-keys`.
- It shares the system's uid, as the fused provider does: Android 8 and later
  give apps in the background a few positions an hour.
- Its `serviceVersion` is 0: another provider in the system takes its place.
- Up to Android 9 each provider has a switch of its own. NestboxLocation turns
  this one on at its first start if the GPS is on, and never again.

There is no geocoder: `Geocoder.isPresent()` is false, and an app that leaves
the address of a position to Android gets none. Apps with a service of their
own do not need it.

`LocationActivity` in `testapps/hello` logs what an app finds: the providers
with their positions, the satellites and the geocoder.

## 6. Not done

- The phone's reported accuracy is not sent: the guest's HAL keeps its own
  (20 m on Android 9/10, 5 m on 11 and later). Android 10 and earlier get
  no speed or bearing: they are in `$GPRMC` only, which those versions'
  HAL would report as a second fix without an altitude. There is no interpolation:
  each sentence uses the latest fix from the phone.
- With simulated GPS the position is fixed: no movement, speed or heading.
- Only `$GPGGA` and `$GPRMC`: no satellite detail (`$GPGSV`), no `$GPVTG`.
  From Android 11 on the HAL makes up the satellites itself, as many as
  `$GPGGA` says, without an elevation or azimuth. It did not mark them as
  used in the fix (`satellites=0` in `dumpsys location`, and nothing for apps
  that count them) before 2027-01-01: `nb-run` patches the HAL of the ROMs so
  far (`GNSS_PATCHES`), later ones have `satellites.py`.
- The guest needs an app to request location for the GNSS HAL to start its
  session; nothing is sent to the HAL until then.
- Host GPS needs the location permission and the phone's location setting
  on; with neither it gives the guest no position.

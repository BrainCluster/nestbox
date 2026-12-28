# GPS (simulated)

Status: simulated GPS, 2026-12-27 (device mapping, issue #12). Host GPS is
not implemented yet.
Code: `runtime/nb-supervisor/src/gps.rs` (the sentences),
`gfpipe.rs` (`qemud:gps`), `broker.rs`, `nb-run` (`--gps`),
`app/.../Library.kt`, `SettingsScreen.kt`, `VmService.kt`.

## 1. Path

```
guest app -> GNSS HAL -> /dev/goldfish_pipe "qemud:gps" -> supervisor (gfpipe.rs -> gps.rs)
```

The guest's GNSS HAL reads the emulator's `qemud:gps` pipe. Until this
change Nestbox held those connections open and never answered them
(`syscalls.md`): a guest that asked for a fix got none, and the HAL's
state thread in system_server must not see end of file (it rereads at once
and uses a whole core). With a simulated position the supervisor writes
NMEA 0183 sentences to the pipe once a second instead.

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

## 2. Settings

Per virtual phone in `container.json` under `settings` (`settings-logs.md`):

| Key | Default | Meaning |
|---|---|---|
| `gps` | `off` | `off`: no position (as before); `simulated`: answer the guest's GNSS HAL with the position below. Unknown values read as `off`. |
| `gpsLat` | 39.9042 | latitude in degrees, -90 to 90 (south negative) |
| `gpsLng` | 116.4074 | longitude in degrees, -180 to 180 (west negative) |
| `gpsAlt` | 43.5 | altitude in metres, -1000 to 20000 |

A value out of range or not a number reads as the default. The Settings
screen has a **Location** section: the radio choices *Simulated GPS* and
*No GPS*, and when simulated, Latitude, Longitude and Altitude (m) fields.
`gps` is a mode string, not an older boolean: a container without the key
reads as `off`, and `true`/`false` also read as `off` (there is no earlier
GPS setting to keep).

`VmService` passes `--gps LAT,LNG,ALT` to `nb-run` when the mode is
`simulated`; `off` passes nothing. The choice takes effect at the virtual
phone's next start (the sentences come from the supervisor's boot
arguments).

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
- `$GPRMC`: status `A`, speed and course 0 (a phone lying still), date
  `ddmmyy`, variation `0.0,W`.
- Each sentence ends `*XX` with the XOR checksum of the bytes between `$`
  and `*`, then CR LF.

Below API 30 only the `$GPGGA` sentence is sent (section 1). `nb-run`
passes the guest's API level (`rom.android_api`) along with the fix.

`gps.rs` has unit tests for the checksums (including a documented example),
the Beijing default, the southern and western hemispheres, leading zeros of
single-digit degrees, the `%06d` time and the variation field, altitude, the
API level's choice of sentences, and what `--gps` accepts and rejects.

## 4. Verification (Redmi K70 Ultra, Android 16 host, Android 13 guest `1236`)

- Unit tests: `gps.rs` 9 tests pass (run standalone with `rustc --test` on
  Windows; the supervisor's other tests need a Unix target). `LibraryTest`
  covers the defaults, round-trip and validation of the settings; 85 unit
  tests in 14 suites, 0 failures.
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

## 5. Not done

- Host GPS: reading the phone's real location (`LocationManager`, runtime
  permission, default off) and sending its coordinates through the same
  sentences. Natural next step; it needs the location permission prompt and
  a foreground-service type, like the microphone.
- The position is fixed: no movement, speed or heading.
- Accuracy is whatever the guest's HAL reports (20 m on Android 9/10, 5 m
  on 11 and later); the sentences carry HDOP 0.9 and the HAL ignores it.
- Only `$GPGGA` and `$GPRMC`: no satellite detail (`$GPGSV`), no `$GPVTG`.
  The fix carries no satellite count (`satellites=0` in `dumpsys location`).
- The guest needs an app to request location for the GNSS HAL to start its
  session; nothing is sent to the HAL until then.

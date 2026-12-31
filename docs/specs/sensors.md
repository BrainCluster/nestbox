# Motion sensors

Status: card D5, 2026-12-03: accelerometer, gyroscope and magnetometer
from the phone. Nestbox's 4.4, 5.1 and 7.1 ROMs tested on the F3; the
other ROMs are listed in section 5.
Code: `runtime/nb-abi/src/devipc.rs` (`SENSORS_SOCK`, `sensors`),
`runtime/nb-supervisor/src/sensors.rs`, `gfpipe.rs` (hands the
connections over), `nb-run` (`--sensors`), `app/.../SensorBridge.kt`,
`DisplayActivity.kt`, `VmService.kt`, `guest/hal/sensors/`
(the HAL).

## 1. Path

```
guest app ─► SensorService ─► sensors HAL ─► qemud:sensors pipe service
   ─► supervisor (sensors.rs) ◄─ run/sensors ◄─ SensorBridge (app, while the
                                                display is shown) ◄─ SensorManager
```

The guest's HAL speaks the emulator's sensors protocol over the emulator's
pipe (`/dev/qemu_pipe` or `/dev/goldfish_pipe`, `pipe:qemud:sensors`), so
Google's images use their own HAL unchanged. Nestbox's own ROMs have their
own HAL (section 3).

## 2. Supervisor

The guest's side, qemud frames (four hex digits of length, then text):

| from | message | meaning |
|---|---|---|
| guest | `list-sensors` | answered with a decimal mask of the sensors, in the boot's layout |
| guest | `list-sensors:gyro` | the same in the 8.0 layout (Nestbox's HAL) |
| guest | `set:<name>:<0\|1>` | `acceleration`, `gyroscope`, `magnetic-field` on or off for this connection |
| guest | `set-delay:<ms>` | how often this connection wants readings |
| supervisor | `<name>:<x>:<y>:<z>` | a reading: `acceleration`, `gyroscope`, `magnetic` |
| supervisor | `guest-sync:<ns>` | its time on `CLOCK_BOOTTIME` (Android 9's HAL and Nestbox's use it) |
| supervisor | `sync:<us>` | the same in microseconds; ends the reading (the older HALs keep their clock's offset to the first one) |

The mask's bits are the HAL's own numbering. The emulator's HAL up to
Android 7.1 has acceleration 0 and magnetic field 1, and no gyroscope.
Android 8's and later number acceleration 0, gyroscope 1 and magnetic
field 2, and so does Nestbox's HAL. `nb-run` answers `list-sensors` in the
first for ROMs with the emulator's devices below API 26
(`sensors::Layout::Old`), the second otherwise. Nestbox's HAL runs on such
ROMs too (4.4), so it asks `list-sensors:gyro`, which is always answered
in the second.

The mask offers what `nb-run --sensors accel,gyro,mag` names: the
phone's sensors, which VmService lists when the virtual phone's **Use
motion sensors** setting is on (the default). Without the flag (a
software-mode boot from `nb.py`, the setting off) the mask is 0. Every
connection is held open even then: Android 9's HAL aborts system_server
on end of file (card E9).

From Android 12 the HAL repeats each sensor's last reading by itself and
complains, 15 times a second for the accelerometer, while it has none. The
app sends readings only while it shows the guest, so for API 31 and later the
supervisor answers the enabling of a sensor with the reading of a phone lying
still with its screen up (`Sensors::first_reading`).

The app's side, `run/sensors` (`SOCK_SEQPACKET`, little-endian): the
supervisor sends `Subscribe {mask, period_us}` (8 bytes) on connect and
whenever the guest's needs change: the union of the sensors enabled on
any connection, at the shortest period asked (5 to 500 ms); mask 0 means
stop. The app sends `Sample {kind, x, y, z, time_ns}` (24 bytes) per
reading. A reading goes to every guest connection that has its sensor
enabled; a connection whose HAL does not read gets nothing beyond 4 KiB
waiting, and readings are dropped whole.

## 3. Nestbox's HAL

`guest/hal/sensors/sensors_nbox.c`, for Nestbox's ROMs up to 7.1, which
had no sensors HAL; `guest/build.sh` copies it into the 4.4, 5.1 and 7.1
device trees. On 4.4 it is `sensors.ranchu` (4.4 finds a HAL by the
hardware's name only); from 5.0 `sensors.nbox`, chosen with
`ro.hardware.sensors=nbox` as the audio HAL is, which also keeps the 7.1
tree's own emulator `sensors.ranchu` out. The emulator's HAL of
those versions has no gyroscope, and its accelerometer claims a range of
2.8 m/s², which a game that scales tilt by `getMaximumRange()` gets
wrong. Nestbox's:

- lists accelerometer (16 g), gyroscope (2000°/s) and magnetometer
  (4912 µT), the ranges of a common phone's parts, as the mask says;
- is a version 1.1 HAL on Android 4.4 and 1.3 on 5.0 and later: batch
  sets the rate, and flush sends its completion event at once (no FIFO);
- asks for its mask with `list-sensors:gyro` (section 2);
- sends `set-delay` with the shortest period of its enabled sensors;
- takes each reading's time from `guest-sync`, never later than now, on
  the clock of `SystemClock.elapsedRealtimeNanos`, which apps compare it
  with: `CLOCK_BOOTTIME` from 5.0. Android 4.4's reads `/dev/alarm`, else
  `CLOCK_MONOTONIC` (its `CLOCK_BOOTTIME` read is disabled), and Nestbox has
  no `/dev/alarm`: there the HAL moves the time back by the phone's time
  asleep, the two clocks' difference.

With all three sensors, Android's SensorService adds its fused sensors
(orientation, rotation vector, gravity, linear acceleration), which old
games use for tilt.

The ROM declares the features `android.hardware.sensor.accelerometer`,
`.gyroscope` and `.compass` (`nbox_core_hardware.xml`); a phone without
one of them gives a guest that lists the feature but not the sensor.

## 4. App

`SensorBridge` runs in `DisplayActivity` from `onStart` to `onStop`: the
guest gets readings only while its display is shown, and a guest app left
running in the background keeps none of the phone's sensors on (a debug
build's `VmService` also runs it without a display on the `SENSORS`
action, for `tools/gametest.py`). It
listens to the sensors the supervisor asks for, at its period (no faster
than 200 Hz, the most an app may ask without `HIGH_SAMPLING_RATE_SENSORS`),
and sends each reading with its own timestamp; the guest shares the
phone's kernel and so its clock. No permission is needed. The display
stays open while its guest restarts, so the bridge connects to each new
guest's socket in turn, trying every second between them.

Axes need no change: the phone and the guest are both portrait-natural,
and the display always shows the guest in its own orientation
(display-input.md section 11), so the phone's axes are the guest's. A
tablet whose natural orientation is landscape would be wrong, as the
display is.

**Simulated readings.** The virtual phone's `sensors` setting
(settings-logs.md section 1) is `host` (the default, as above), `simulated`
or `off`; the older `true`/`false` values read as `host`/`off`. With
`simulated`, `VmService` passes `--sensors accel,gyro,mag` whatever sensors
the phone has, so the guest lists all three kinds; `SensorBridge` does not
register the phone's `SensorManager` listeners and instead sends a fixed
`Sample` for each kind the guest subscribes to, at the guest's period: a
phone lying still on a table, facing magnetic north -

| Kind | x | y | z |
|---|---|---|---|
| accelerometer | 0 | 0 | 9.81 m/s² |
| gyroscope | 0 | 0 | 0 |
| magnetometer | 0 | 42 | 0 µT |

Each reading carries the current `SystemClock.elapsedRealtimeNanos()` as its
timestamp, the clock of `CLOCK_BOOTTIME` that the phone's own sensor events
use and apps compare it with (section 3); it does not stop while the phone
sleeps. The values do not change, so tilt, shake and compass apps see a
motionless phone. `off` passes no `--sensors`: the guest lists no motion sensors.

`host` and `simulated` both pass `--sensors`, so the guest's sensor list is
the same; the mode is read in `SensorBridge` when the display opens and the
guest subscribes, so switching between them takes effect when the display
is opened again. `off` changes the `--sensors` boot argument and therefore
takes effect at the virtual phone's next start.

## 5. ROMs

| ROM | HAL | sensors |
|---|---|---|
| Nestbox 4.4 | Nestbox's (`sensors.ranchu`) | all three |
| Nestbox 5.1, 7.1 | Nestbox's (`sensors.nbox`) | all three |
| Nestbox 9 | the emulator's `sensors.ranchu` (8.0 and later layout) | all three; accelerometer range 2.8 m/s² |
| Google's 4.4, 5.1, 7.1 | the emulator's | accelerometer, magnetometer |
| Google's 9 | the emulator's | all three |

## 6. Tests

`supervisor` unit tests (`sensors::tests`): masks per layout, framing,
subscriptions. `nb-abi`: the packet formats. `SettingsTest`: the setting.

`python tools/nb.py guest sensortest`, after `guest installtest`, with
the guest started by the app (`guest boot --gpu`), its display shown and
the phone lying still: the guest lists the sensors; `SensorActivity`
(testapps/hello) reads each at `SENSOR_DELAY_GAME` for 3 s and gets 25 Hz
or more, a phone at rest (gravity 8.5 to 11 m/s², rotation under
0.3 rad/s, a field of 10 to 150 µT), timestamps at most 200 ms old, and on
Nestbox's HAL an accelerometer range of at least 2 g; the phone listens
while the guest app does, and after it keeps at most the accelerometer
(the guest's window manager listens to it for auto-rotation).

Results, 2026-12-04, F3, Nestbox 4.4: 15 of 15, about 50 Hz per sensor,
readings 6 to 23 ms old; again after restarting the guest under an open
display. 2026-12-04, F3, Nestbox 5.1 and 7.1 (new phones from the
rebuilt ROMs): 15 of 15 each, 48 to 50 Hz per sensor, readings 7 to 22 ms
old.

## 7. Not done

- Other sensors: light, proximity, pressure, step counter, the
  uncalibrated and wake-up variants.
- Readings stop while the display is hidden; the guest is not told.
- No direct channels or FIFOs: every reading crosses the supervisor.

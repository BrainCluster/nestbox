# Audio

Status: output implemented for M5 (card X1), 2026-11-26; Nestbox's own HAL
and the microphone for M6 (card R6), 2026-11-27.
Code: `runtime/nb-abi/src/devipc.rs` (`audio`, `pcm`, `DEV_EAC`, `DEV_PCM`,
`AUDIO_SOCK`, `MIC_SOCK`), `runtime/nb-shim/src/dev.rs` (`open_eac`,
`open_pcm`), `runtime/nb-supervisor/src/audio.rs`, `devhub.rs`, `nb-run`
(HAL binding), `guest/device/nbox_arm64/audio/` (the HAL),
`app/.../AudioOut.kt`, `AudioIn.kt`.

## 1. Path

```
Nestbox's ROM (nbox_arm64):
guest app ─► AudioFlinger ─► audio.primary.nbox ─► /dev/nbpcm, one connection per stream
   ─► supervisor (audio.rs) ─► run/audio ─► AudioOut (app) ─► AudioTrack
                            ◄─ run/mic   ◄─ AudioIn (app)  ◄─ AudioRecord

SDK images:
guest app ─► AudioFlinger ─► audio.primary.goldfish_legacy ─► /dev/eac
   ─► supervisor (audio.rs) ─► run/audio ─► AudioOut (app)      (microphone: silence)
```

Without the app's player or microphone (a software-mode boot from
`nb.py`), the supervisor consumes output and produces silent input in real
time, so the guest behaves the same.

## 2. Guest devices

Both are connections to the supervisor's `dev` socket that name the device
in their first packet (display-input.md section 3).

### 2.1 `/dev/eac` (SDK images)

The images ship two emulator audio HALs. `audio.primary.goldfish` drives
an ALSA card through tinyalsa (control and PCM ioctls, `/proc/asound`).
`audio.primary.goldfish_legacy` writes raw PCM to `/dev/eac` and reads the
microphone from it. Emulating the second is a byte stream; `nb-run` binds
the first library's path to the second, so the guest loads it under the
name its `ro.hardware.audio.primary` asks for. The binding is skipped for
an image without `goldfish_legacy` (Nestbox's ROM).

The shim sets the socket's send buffer to 8 KiB, about 43 ms of sound: the
emulator's device blocked `write` until the sound had played, and
AudioFlinger's mixer relies on that for timing. Output: 48 kHz, stereo,
signed 16-bit little-endian (the mixer takes the highest rate in the
image's `audio_policy.conf`; a 440 Hz tone played at an assumed 44.1 kHz
came out at 403 Hz). Input: 8 kHz mono 16-bit, always silence: the device
is open all the time, so nothing says when the guest records. The
supervisor's send buffer on it is the smallest the kernel allows, so
silence does not pile up while nobody records (it did: a 3 s recording
read in 0.86 s).

Android 5's emulator image has no `goldfish_legacy`: its
`audio.primary.goldfish` (audio_hw_generic) is the `/dev/eac` HAL, and it
plays at 44.1 kHz stereo (8 kHz mono in). `profile::Compat::eac_rate`
gives the supervisor the image's rate, and the output is converted to the
player's format (section 3). A 440 Hz tone came out at 478 Hz before.

### 2.2 `/dev/nbpcm` (Nestbox's ROM)

`audio.primary.nbox` (card R6) opens one connection per stream when the
stream starts playing or recording, and closes it on standby. Its second
packet is a 16-byte header, `devipc::pcm::Open`, little-endian:

| field | |
|---|---|
| magic | `0x4350424e` ("NBPC") |
| dir | 0 output, 1 input |
| rate | 8000 to 48000 |
| channels | 1 or 2 |

Then raw PCM, signed 16-bit little-endian, one way. Output streams are
48 kHz stereo (the HAL offers nothing else; AudioFlinger resamples) with
the same 8 KiB send buffer as `/dev/eac`, set by the HAL. Input streams
take the client's format: `audio_policy.conf` lists 8000, 11025, 16000,
22050, 24000, 32000, 44100 and 48000 Hz, mono and stereo, so AudioFlinger
opens the input as the app asked and needs no resampler. The supervisor
sends input in packets of at most 4096 bytes (`IN_PACKET_MAX`), which the
HAL reads whole: a shorter `recv` on a `SOCK_SEQPACKET` socket drops the
rest of the packet.

The HAL keeps the mixer's time when the supervisor is gone (it sleeps as
long as the sound lasts) and mutes input itself (`set_mic_mute`).

Android 4.4's HAL (`nbox4_arm`) also paces output itself when connected:
`write` returns one period (about 21 ms) at a time on a clock, at most four
periods ahead of real time, and a write that blocked moves the clock
rather than being caught up. Passing the player's back-pressure straight
on made the guest's mixer run in the phone's bursts (two periods back to
back for a 40 ms deep-buffer output); an app that refills its track when
half of it is free, as 4.4's `AudioTrack` wakes it, then had too little
ready for the second period, and that period was silent for it (Where's
My Water's FMOD music: about 2% of periods; none since). The other ROMs'
HALs still pass the back-pressure on.

The HAL also
reports a presentation position of frames written minus its latency
(160 ms: the socket, the player's buffer and the phone's output; an
estimate).

### 2.3 tinyalsa (Android 11 to 13, 2026-12-27)

Android 11 to 13 had no sound: their emulator HAL
(`android.hardware.audio@N.0-impl.ranchu`, in Nestbox's ROMs as well) has no
`/dev/eac` twin. It drives an ALSA card through tinyalsa, found none, threw
the sound away and "recorded" its built-in 220 Hz tone.

`libnb_tinyalsa.so` (`runtime/nb-tinyalsa`) is Nestbox's own tinyalsa with
only the functions that HAL calls. Each PCM stream is a `/dev/nbpcm`
connection (2.2), opened when the guest starts playing or recording, so the
phone's microphone works too; the format is the HAL's (44.1 kHz stereo on 11
and 12), converted by the supervisor. `nb-run` binds it over
`/vendor/lib64/libtinyalsav2.so` (13) or the VNDK's `libtinyalsa.so` (11,
12). Only one of them: the linker turns the open file back into a guest path
to check that the library may be used, and that gives the first path the file
is bound at. The HAL gives a stream up when `mixer_open` returns null, so
there is a mixer without controls.

## 3. Supervisor

`/dev/eac`, per connection, two threads:

- **speaker**: reads PCM packets. With a player connected, writes them to
  it, blocking: the player's pace becomes the guest's. Without one, sleeps
  as long as the sound would have played, keeping at most 50 ms of lead,
  so the guest's mixer is paced the same either way and never spins.
- **microphone**: sends 20 ms packets of silence every 20 ms; blocks once
  its small send buffer is full.

`/dev/nbpcm`, one thread per stream: an output stream runs the speaker
above.

What waits in the socket to the player is limited to 8 KiB, about 43 ms
(2026-12-27). With the socket's default size a mixer that leaves its pace to
the player (every ROM but 4.4's) filled it, and the sound was late by all of
that for as long as it played: on Android 7.1 554 ms there and 98 ms in the
track, now 42 and 49 ms.

The player takes 48 kHz stereo. Output in another format, 8 to 48 kHz
(4 to 192 kHz accepted), mono or stereo, is converted on the way
(`resample.rs`, linear interpolation, mono to both channels; card E5,
2026-11-30). Before, such output was only consumed: Android 5's 44.1 kHz
`/dev/eac` and any Nestbox HAL stream at another rate were silent on the
phone or, sent as they were, played at the wrong pitch. An input stream takes the
app's microphone connection if there is one and no other stream holds it,
sends it a start command, and forwards what comes back; if nothing comes
for 100 ms it sends 100 ms of silence, so the guest's clock keeps going.
When the guest closes the stream it sends a stop command and puts the
connection back. Without the app's microphone: silence in real time.

The app's player connects to `run/audio`, its microphone to `run/mic`
(both `SOCK_SEQPACKET`); a new connection replaces the old one. On
`run/mic` the supervisor sends 12-byte commands, `[1, rate, channels]` to
start and `[0, 0, 0]` to stop (`devipc::pcm::MicCommand`); the app sends
raw PCM in the format asked, whole frames per packet.

## 4. App

`AudioOut` (started and stopped by `VmService` with the guest) connects to
`run/audio` and writes every packet to an `AudioTrack` (media usage, 48 kHz
stereo). The track is paused after 500 ms without sound, so an idle guest
holds no audio session.

The track asks for the phone's low-latency path and starts with 50 ms of
buffer (without that path: the phone's own minimum, if that is more). Each
time it runs dry while the guest plays, it gets 10 ms more, up to 100 ms or
the phone's minimum.

### 4.1 Audio focus (2026-12-27)

The guest's sound takes part in the phone's audio focus as one app's
(`SoundFocus`, decisions only; `AudioOut` carries them out). Which guest app
plays is not known in the host app, so the sound itself decides:

| | |
|---|---|
| 1.5 s of sound that is more than silence | the focus is asked for (`AUDIOFOCUS_GAIN`): music on the phone pauses. A key click or a notification is shorter and only mixes |
| 5 s of silence | given back |
| another app plays something short over it | a fifth of the volume (-14 dB) meanwhile |
| another app needs it for a time (a call) | silent until Android gives it back |
| another app takes it for good (music started there) | silent until the user opens the guest's display again: a game in the background must not stop the music |
| Android refuses it | the sound mixes; asked again after 3 s |

The guest goes on playing while it is silent and does not hear of the focus.
With the virtual phone's **Play sound beside other apps** setting
(`mixSound`, settings-logs.md) nothing is asked for and the sound always
mixes, as before.

`AudioIn` connects to `run/mic`. Between a start and a stop it records
with an `AudioRecord` (source `MIC`) in the guest's format and sends 20 ms
packets. It records only while a guest app records, and only when:

- the virtual phone's **Use the microphone** setting is on (off by
  default; settings-logs.md). Turning it on asks for the microphone
  permission through Android's own dialog; if the user declines, the
  setting is saved off;
- the app has the permission when the guest starts, and Android lets
  `VmService` run as a foreground service of type `microphone` (it must be
  started while the app is in the foreground, which it is when the user
  starts the guest).

Otherwise it sends silence in real time. The phone shows its usual
microphone indicator while the guest records.

Debuggable builds log the level and pitch (from zero crossings) once a
second while sound arrives or is sent (`NestboxAudio`), with how much of it
waited at most, in the socket and in the track, and can send a
test tone instead of the microphone: the frequency in the container's
`mic-test-tone` file, read when `VmService` starts the guest
(`nb.py guest boot --gpu --mic-tone HZ`). The tone needs no permission.

## 5. Tests

`python tools/nb.py guest audiotest`, after `guest installtest` (which
installs `testapps/hello` with its `ToneActivity` and `RecordActivity`):

- plays a 3 s 440 Hz tone; checks that the guest's mixer has an output
  and that the tone takes real time to play; with the app's player
  connected (`guest boot --gpu`), that the phone received sound at 430 to
  450 Hz;
- records 3 s at 48 kHz mono and at 16 kHz stereo (the test grants the
  guest app its permission with `pm grant`): checks that every frame
  arrives and the recording takes real time (2.5 to 6 s); with the test
  tone on Nestbox's HAL (`guest boot --gpu --mic-tone 1000`), that the
  guest hears it within 3% and the app recorded in the guest's format;
  otherwise, that the guest hears silence.

Measured on the reference phone, Nestbox's ROM (2026-11-27): 13/13 with
the tone (heard at 999 Hz in both formats, 2,986 to 2,990 ms for 3 s),
11/11 in GPU mode without it, 9/9 in software mode; the SDK image 11/11.
After a recording no stream threads remain and the idle supervisor uses
0.3% of a core.

Not automated: the phone's real microphone, which needs the user to allow
it (section 4).

## 6. Not done

- Volume and mute of the phone apply on top of the guest's own volume.
- The guest's apps do not hear of the phone's audio focus.
- The HAL's presentation position is a fixed estimate of 160 ms: about 42 ms
  in the guest's socket, 42 ms in the player's, 50 ms in the track and some
  20 ms in the reference phone's output. Bluetooth adds more, unseen.
- One recording at a time uses the microphone; a second concurrent stream
  (AudioFlinger opens one per input profile) hears silence.
- The SDK images' microphone stays silent.

# Audio

Status: implemented for M5 (card X1), 2026-11-26.
Code: `runtime/nb-abi/src/devipc.rs` (`audio`, `DEV_EAC`, `AUDIO_SOCK`),
`runtime/nb-shim/src/dev.rs` (`open_eac`), `runtime/nb-supervisor/src/audio.rs`,
`devhub.rs`, `nb-run` (HAL binding), `app/.../AudioOut.kt`.

## 1. Path

```
guest app ─► AudioFlinger (audioserver) ─► audio.primary.goldfish_legacy
   ─► write("/dev/eac", PCM) ─► supervisor (audio.rs) ─► run/audio ─► AudioOut (app)
                                    │ no player: consumed in real time      └► AudioTrack
```

The image ships two emulator audio HALs. `audio.primary.goldfish` drives
an ALSA card through tinyalsa (control and PCM ioctls, `/proc/asound`).
`audio.primary.goldfish_legacy` writes raw PCM to `/dev/eac` and reads the
microphone from it. Emulating the second is a byte stream; `nb-run` binds
the first library's path to the second, so the guest loads it under the
name its `ro.hardware.audio.primary` asks for. Nestbox's own ROM
(`nbox_arm64`, AOSP 7.1.2) ships the `/dev/eac` HAL itself as
`audio.primary.goldfish`; the binding is skipped there because the image has
no `goldfish_legacy` library. That HAL plays at a fixed 44100 Hz, which
Nestbox would play 9% high (a 440 Hz tone at 478 Hz); the ROM patches it
to 48000 Hz and ships an `audio_policy.conf` asking for that rate
(rom-build.md section 4).

## 2. `/dev/eac`

`open` connects to the supervisor's `dev` socket and names the device
`eac` (display-input.md section 3). The shim sets the socket's send buffer
to 8 KiB, about 43 ms of sound: the emulator's device blocked `write` until
the sound had played, and AudioFlinger's mixer relies on that for timing.

Format, as the guest's mixer uses it: 48 kHz, stereo, signed 16-bit
little-endian for output; 8 kHz mono 16-bit for input. The HAL passes on
whatever rate the mixer asks for, and the mixer takes the highest rate in
the image's `audio_policy.conf`, 48000. (Measured: a 440 Hz tone played at
an assumed 44.1 kHz came out at 403 Hz.)

## 3. Supervisor

Per guest connection, two threads:

- **speaker**: reads PCM packets. With a player connected, writes them to
  it, blocking: the player's pace becomes the guest's. Without one,
  sleeps as long as the sound would have played, keeping at most 50 ms of
  lead, so the guest's mixer is paced the same either way and never spins.
- **microphone**: sends 20 ms packets of silence every 20 ms. It blocks once
  the guest's receive buffer is full, so it costs nothing while nobody
  records.

Players connect to `run/audio` (`SOCK_SEQPACKET`); a new player replaces
the old one.

## 4. App

`AudioOut` (started and stopped by `VmService` with the guest) connects to
`run/audio` and writes every packet to an `AudioTrack` (media usage, 48 kHz
stereo, about 100 ms of buffer). The track is paused after 500 ms without
sound, so an idle guest holds no audio session.

Debuggable builds log the level and the pitch (from zero crossings) once a
second while sound arrives (`NestboxAudio`); the audio test reads them.

## 5. Tests

`python tools/nb.py guest audiotest`, after `guest installtest` (which
installs `testapps/hello` with its `ToneActivity`): plays a 3 s 440 Hz tone;
checks that the guest's mixer has an output and that the tone takes real
time to play. When a player is connected (guest started by `VmService`:
`guest boot --gpu`), also checks that the phone received sound at 430 to
450 Hz.

Measured: 440 Hz at the phone; about 192 KiB/s of PCM while playing; idle
CPU unchanged at 1% of a core.

## 6. Not done

- Microphone: silence only.
- Volume and mute of the phone apply on top of the guest's own volume.
- No audio focus: the guest's sound mixes with the phone's other sound.
- Latency not measured; the buffers add about 150 ms.

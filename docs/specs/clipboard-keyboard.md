# Clipboard and keyboard

Status: implemented for M5 (card X3), 2026-11-26.
Code: `runtime/nb-abi/src/devipc.rs` (`input::KEYBOARD`, `key_for_char`,
`CLIP_SOCK`), `runtime/nb-shim/src/dev.rs` (evdev bits),
`runtime/nb-supervisor/src/clip.rs`, `clipproto.rs`, `gfpipe.rs`,
`hostcli.rs` (`nb-run clip`, `nb-run input … text`),
`app/.../KeyMap.kt`, `ClipSync.kt`, `DisplayActivity.kt`.

## 1. Keyboard

The guest's one input device (`nestbox-input`, display-input.md section 4)
is a touch screen and a full PC keyboard together. Besides the earlier
keys it reports the Linux key codes 1–88 (Escape to F12: letters, digits,
punctuation, modifiers, keypad), 96–111 (right Ctrl and Alt, the
navigation block) and 125–126 (Meta). The guest reads it with
`Generic.kl` and `Generic.kcm` (`type FULL`), so it is an alphabetic
keyboard (`KeyboardType: 2`) and all of the guest's own shortcuts work:
Ctrl+A, Ctrl+C, Ctrl+V, Ctrl+X, arrows, Tab, and so on.

With a hardware keyboard present, Android hides the on-screen keyboard
unless `show_ime_with_hard_keyboard` is set. The emulator image already sets
it (checked: 1), so the guest's own keyboard still shows for touch typing.

### Phone to guest

`DisplayActivity.dispatchKeyEvent` sends every key it can map:

1. The Android key code goes through `KeyMap.forKeyCode` to the Linux
   key that `Generic.kl` maps back to the same key code. The key code is
   used rather than the phone's scan code so that every source works the
   same way: USB and Bluetooth keyboards, `input keyevent` / `input text`,
   and the phone's Back and volume keys.
2. A key with no Linux key but with a character (a virtual keyboard's
   `KEYCODE_AT`), and `ACTION_MULTIPLE` text, is typed as US-keyboard keys
   (`KeyMap.forChar`, with Shift where needed).
3. Anything else goes to the phone as usual.

The phone's key repeats are dropped, because the guest repeats held keys
itself. Keys still down when the display stops are released.

Characters that no US-keyboard key types (accents, emoji, other scripts)
cannot be typed this way. Paste them, or type them with the guest's
on-screen keyboard.

## 2. Clipboard

### Guest side

The guest's `ClipboardService` runs `HostClipboardMonitor` when
`ro.kernel.qemu` is 1. The SDK's 7.1 images have it; AOSP added it in 8.0,
and Nestbox's own ROM carries it patched into 7.1.2 (rom-build.md
section 7). It holds the pipe service `clipboard` open (the
emulator pipe, `gfpipe.rs`). Both ways, a message is a 32-bit
little-endian length followed by that many bytes of UTF-8 text
(`clipproto.rs`). From Android 12 on the class is
`EmulatorClipboardMonitor`: it runs when `ro.boot.qemu` is 1
(`androidboot.qemu=1`, which `profile.rs` adds from API 31 on) and
connects over vsock to port 5000 of the host instead, where it names the
same service (syscalls.md section 15.2); the messages are the same:

- an app in the guest copies text → the guest sends it;
- the host sends text → it becomes the guest's clipboard for every user,
  and the guest does not send it back.

The pipe hub hands the connection to `clip.rs` once the service is named.
A new connection replaces the old one. Whatever the host set before the
guest connected is sent as soon as it does.

### Host side: `run/clip`

`SOCK_SEQPACKET`. Every packet, both ways, is one tag byte `c` followed by
the whole clipboard as UTF-8 text. The tag keeps an empty clipboard apart
from end of file, which Java's `LocalSocket` cannot do. On connect the
supervisor sends the current text. After that it sends one packet each
time the guest copies. A client's packet becomes the guest's clipboard and
is passed on to the other clients. Text is cut to 128 KiB at a character
boundary.

### App: `ClipSync`

Started and stopped with the guest by `VmService`.

- **Guest → phone**: each packet after the first becomes the phone's
  clipboard (label "Nestbox guest").
- **Phone → guest**: when `DisplayActivity` gets the window focus, and on
  every clipboard change while it has it, the phone's clip text is sent if
  it is new. Android lets an app read the clipboard only while it has the
  focus, and that is also the only time the user can paste into the guest.
  The clip is read only when its timestamp changed, because each read
  makes Android show the user a "Nestbox pasted from your clipboard"
  notice. The text both sides last agreed on is never sent back to where
  it came from.

**Privacy.** As in the emulator, any app in the guest can read what was on
the phone's clipboard when the guest's screen was last open. A per-VM
switch belongs to the settings card (K7).

## 3. Tests

`python tools/nb.py guest keytest`, after `guest installtest` (which
installs `testapps/hello` with its `TextActivity`, a text field that logs
its text):

1. types `Hello,World!1@x` through the supervisor (`nb-run input … text`);
2. Backspace;
3. sets the guest's clipboard to non-ASCII text from the host (`nb-run clip
   set`) and pastes it with Ctrl+V;
4. copies the field with Ctrl+A, Ctrl+C and reads it from the host.

When the app's display has the phone's focus (GPU mode, guest started by
`VmService`, phone unlocked), it also types with the phone's `input text`
through the display, checks that a guest copy becomes the phone's
clipboard, and checks that text copied on the phone (the debug test
runner activity's `setclip` extra) pastes in the guest.

`nb-run clip <dir> [get | set TEXT | wait SECONDS]` and `nb-run input <dir>
text TEXT | key CODE [CODE…]` (a chord: `key 29 47` is Ctrl+V) are there
for driving a guest by hand too.

## 4. Not done

- IME text from the phone's own on-screen keyboard: the display does not
  take the phone's keyboard; the guest's own keyboard is used for touch.
- Non-US keyboard layouts: the guest assumes US, whatever the phone's
  layout. Characters come out right for anything `KeyMap.forChar` covers,
  but the keys of a German keyboard type their US meaning.
- Clipboard content other than text (images, URIs).

# SP7 — Host IPC: the app's UI and the `:vm` process

Status: accepted for M5 (cards K1, K2, K3), 2026-11-26. Several phones at
once (card P5, section 2): 2026-12-20.
Code: `app/src/main/aidl/org/nestbox/app/ipc/`, `app/.../VmService.kt`,
`VmSlots.kt`, `ContainerLock.kt`, `VmClient.kt`, `VmStateMachine.kt`.

Display and input between the app and the guest go through the supervisor's
sockets, not through this interface: display-input.md, audio.md,
clipboard-keyboard.md. This spec covers what crosses between the app's two
processes.

## 1. Processes

```
UI process (org.nestbox.app)            :vm process (org.nestbox.app:vm)
  MainActivity, DisplayActivity,          VmService (foreground, specialUse)
  InstallActivity                           ├ supervisor: libnb_run.so run --boot  (child process)
     │                                      ├ Renderer (libnbrender.so, GPU)
     │  IVmService / IVmCallback (AIDL)     ├ AudioOut
     └──────────────────────────────────────┤ ClipSync
     │                                      └ boot watcher
     │  run/host (display, input), run/clip are reached directly by both
```

- **UI process**: screens. It may die at any time, for example when the
  user swipes the app away. The guest does not notice.
- **`:vm` process**: `VmService`, started with `startForegroundService` so
  it outlives every activity, plus everything that must live as long as the
  guest. The supervisor is its child process, not a library loaded into it.
  The guest's processes are forked from the supervisor, and fork needs a
  single-threaded parent (SP2). A JVM never is one. If `:vm` dies, the
  supervisor gets SIGKILL through `PR_SET_PDEATHSIG` and the guest goes
  with it.

The `nb-host` JNI library planned in PLAN.md section 4 is therefore not
needed. The renderer is the only native code `:vm` loads.

## 2. Several running containers: slots

A phone may hold several containers (`containers/<id>/`, SP8), and up to
three run at the same time (card P5). Each runs in a **slot**: a
`VmService` in a process of its own, `VmService` in `:vm` (slot 0),
`VmService1` in `:vm1`, `VmService2` in `:vm2` (`VmSlots`). The renderer,
the sound, the clipboard link and the battery are one per process, so a
slot is the whole of section 1's `:vm` for one guest, and the code that
runs a guest did not change for it. Only slot 0 runs the jobs (section
4.1); the others answer `false` to them.

- **Priority:** the UI binds with `BIND_IMPORTANT` (2026-12-25): the slots
  count as much as the UI's own process. While Nestbox is on the screen they
  are in Android's `top-app` group; the guest's processes are children, which
  Android does not move later, so they stay in the group their boot started
  in. Before, that was `foreground`, which on the F3 has one fast core fewer
  and lower clocks: 1080p H.264 on Android 13 showed 3 to 5 frames per second
  there and shows all 30 in `top-app`. A guest keeps the group when Nestbox
  goes to the background. A guest started from outside the UI (`nb.py` without
  the app open) is in `foreground`; compare speeds only within one group
  (`/proc/<pid>/cgroup`). Android also no longer ends `:vm` before the UI
  that shows it when memory runs short; `nb-run` gives the guest's own
  processes the score they had before (`oom_score_adj` 200), so that a
  runaway guest program goes before the rest of the phone.
- **Which slot:** the UI binds every slot (`BIND_AUTO_CREATE`; an idle slot
  is a small process with no guest and no renderer) and starts a phone in
  the lowest stopped slot whose renderer fits (`rendererFits`): a process
  keeps the first renderer it loads, the phone's GPU or SwiftShader, so a
  phone started again after its GPU setting changed kept drawing with the
  other one. If none fits, the lowest stopped slot. With all three in use, `VmClient.start` answers
  `NO_SLOT` and the home screen says to stop one first.
- **Never twice:** a slot holds its container's lock (`ContainerLock`, an
  `fcntl` lock on `files/locks/<id>.lock`) from `start` until the
  supervisor has exited; `start` fails while another process holds it.
  Deleting a container (slot 0's job) holds the same lock, so a phone is
  not started while it is deleted, and `deleteContainer` fails while it
  runs in any slot. The kernel lets go of the lock when a process dies.
- **Memory:** each guest takes what it would alone; nothing checks
  beforehand whether another one fits. If Android runs short and kills a
  slot's process, that slot's guest ends with it (section 1).
- **Display:** each phone has its own `DisplayActivity` in a task of its own
  (the phone in the intent's data, `documentLaunchMode="intoExisting"`),
  listed under the phone's name in the phone's recent apps, so the user
  switches between phones there. Its surface goes to its own slot's
  renderer. "Back to Nestbox" brings the home screen's task forward and
  leaves the phone's task where it is; the task removes itself when its
  phone stops, wherever it was stopped from.

## 3. States

```
          start              guest boot completed
Stopped ─────────► Starting ─────────────────────► Running
   ▲                 │  │                             │
   │   supervisor    │  │ stop                        │ stop
   │   exited        │  ▼                             ▼
   └──────────────── Stopping ◄───────────────────────┘
   ▲     exited  (also: supervisor exits in Starting/Running → Stopped with error)
```

| State | Meaning |
|---|---|
| `STOPPED` (0) | no supervisor. `error` says why the last run ended, if it failed |
| `STARTING` (1) | the supervisor runs; the guest has not finished booting |
| `RUNNING` (2) | the guest's `sys.boot_completed` is `1` |
| `STOPPING` (3) | SIGTERM sent; waiting for the supervisor to exit (at most 10 s, then SIGKILL) |

The boot watcher runs `getprop sys.boot_completed` in the guest through
`nb-run run` every 2 s while `STARTING`. A guest that has not finished
booting after 5 minutes stays `STARTING`; the user can stop it.

The transitions are a pure class (`VmStateMachine`), unit-tested on the
build machine.

## 4. AIDL

Package `org.nestbox.app.ipc`.

```aidl
parcelable VmStatus {
    int state;                  // section 3
    @nullable String containerId;
    boolean gpu;                // the guest renders with the phone's GPU
    @nullable String error;     // STOPPED after a failure: what happened
    int width; int height;      // the guest's display mode
}

interface IVmService {
    const int API_VERSION = 1;
    int apiVersion();
    VmStatus status();
    // False (and nothing changes) if a container runs or `containerId`
    // does not exist.
    boolean start(String containerId, boolean gpu);
    boolean rendererFits(String containerId, boolean gpu); // section 2
    void stop();
    // Called at once with the current status, then on every change.
    void addCallback(IVmCallback callback);
    void removeCallback(IVmCallback callback);
    // GPU mode: show the guest on `surface` (`width` x `height` pixels).
    // False without a GPU-rendered guest.
    int attachSurface(in Surface surface, int width, int height, int rotation); // a token; 0: none
    void detachSurface(int token); // only if that attachment is still current
    // The phone's clipboard text, for the guest (clipboard-keyboard.md).
    void offerClipboard(String text);
}

oneway interface IVmCallback {
    void onStatus(in VmStatus status);
}
```

- Only the app's own processes may bind: `VmService` is not exported.
- Callbacks are `oneway`, so a UI process that hangs or dies cannot block
  `:vm`. Dead callbacks are dropped (`RemoteCallbackList`).
- `apiVersion` is for a future split into separate APKs. Within one APK
  both sides always match.

### 4.1 Jobs (cards K4, K5)

Long work on ROMs and containers also runs in `:vm`, so that it continues
while the user is elsewhere: Android freezes a background app, and its
child processes with it. While a job runs, `VmService` stays in the
foreground with the job's progress in its notification.

```aidl
parcelable JobStatus {
    int kind;    // NONE 0, IMPORT_ROM 1, CREATE_CONTAINER 2, DELETE_CONTAINER 3, DELETE_ROM 4
    int state;   // IDLE 0, RUNNING 1, DONE 2, FAILED 3, NEEDS_CONFIRMATION 4
    @nullable String target;   // the ROM or container, once known
    long done; long total;     // bytes; total 0 when unknown
    @nullable String message;  // what to tell the user at the end
}
// IVmService:
boolean importRom(in ParcelFileDescriptor pkg, long size, boolean allowUnsigned);
boolean downloadRom(String url, boolean allowUnsigned);   // https only
boolean createContainer(String romId, String name);
boolean deleteContainer(String containerId);              // not while it runs
boolean deleteRom(String romId);
JobStatus job();
// This slot's process id and PSS in KB, for VmStats (display-input.md section 14).
int pid();
long memoryKb();
// IVmCallback:
void onJob(in JobStatus job);
```

One job at a time: a call while one runs returns false. An unsigned ROM
ends in `NEEDS_CONFIRMATION`. The UI asks the user and, on a yes, imports
again with `allowUnsigned`. That costs little: the importer stops before
the payload (container-layout.md section 3.0.1). The picked file crosses
as a `ParcelFileDescriptor`, so `:vm` reads it without a copy. The work is
`nb-run rom import -`, `nb-run extract` and `nb-run delete` (`VmJobs`).

## 5. Intents

`VmService` also takes intents, for the notification and for the PC-side
driver (`nb.py guest boot --gpu`):

| Action | Extras |
|---|---|
| `org.nestbox.app.START` | `container` (default `main`), `gpu` (default true) |
| `org.nestbox.app.STOP` | `container`: only the slot running it stops; none: the slot's guest |

Each slot posts its own notification, named after its phone, with Stop.
The PC-side driver starts in slot 0 and sends STOP and SHOT to every slot
(`VmSlots.sendToAll`, `nb.py`'s `VM_SLOTS`).

`IVmService.start` sends the same intent to the service itself, so a start
through the binder also makes the service a started foreground service that
outlives the binding.

## 6. Kotlin side

`VmClient` (UI process) binds every slot while the UI process lives and
exposes their statuses as `slots`, a `StateFlow` of one status per slot.
Callers name a phone by its container id: `start`, `stop`, `attachSurface`,
`offerClipboard`, `statusOf` and `slotOf` find its slot.

## 7. Tests

- `VmStateMachineTest` (build machine): every transition, and that events
  that do not apply in a state are ignored.
- `IpcRoundTripTest` (instrumentation, `app/src/androidTest`): a fake
  `IVmService` in a separate process (`:fake`). Calls every method across
  the process boundary and checks that callbacks arrive.
- `HomeScreenTest` (instrumentation): the home screen against fake data;
  every user action reaches `HomeActions` with the right arguments.
- `VmJobsTest` (instrumentation, real files): makes a container from an
  installed ROM, boots it, deletes it, and checks that the phone's shared
  folder survived the delete.
- `VmServiceTest` (instrumentation, real guest): starts container `main`,
  waits for `RUNNING`, stops it, waits for `STOPPED`. It needs an
  installed rootfs (`nb.py guest setup`) and takes about a minute.
- `MultiPhoneTest` (instrumentation, real guests; card P5): starts two
  phones (argument `phones`, default `main,android-5-1-1`) in two slots,
  checks that each runs its own system, that neither starts twice or is
  deleted while it runs, and that the stats count each one's own
  processes; stops one while the other keeps running.

Run them with `python tools/nb.py instrument`. Never with Gradle's
`connectedAndroidTest`: it uninstalls the app afterwards, which deletes
every container.

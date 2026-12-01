# SP7 — Host IPC: the app's UI and the `:vm` process

Status: accepted for M5 (cards K1, K2, K3), 2026-11-26.
Code: `app/src/main/aidl/org/nestbox/app/ipc/`, `app/.../VmService.kt`,
`VmClient.kt`, `VmStateMachine.kt`.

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

## 2. One running container

A phone may hold several containers (`containers/<id>/`, SP8), but only one
runs at a time. The renderer is one instance per process, and two guests
would compete for memory a phone rarely has. `start` for a second
container while one runs fails. The UI offers to stop the first.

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
| `org.nestbox.app.STOP` | none |

`IVmService.start` sends the same intent to the service itself, so a start
through the binder also makes the service a started foreground service that
outlives the binding.

## 6. Kotlin side

`VmClient` (UI process) binds the service while one of its users is alive
and exposes the status as a `StateFlow<VmStatus>`. Activities call
`VmClient.get(context)` and observe `status`.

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

Run them with `python tools/nb.py instrument`. Never with Gradle's
`connectedAndroidTest`: it uninstalls the app afterwards, which deletes
every container.

package org.nestbox.app.ipc;

import android.os.ParcelFileDescriptor;
import android.view.Surface;
import org.nestbox.app.ipc.IVmCallback;
import org.nestbox.app.ipc.JobStatus;
import org.nestbox.app.ipc.VmStatus;

/** The :vm process's service (docs/specs/host-ipc.md section 4). */
interface IVmService {
    const int API_VERSION = 1;

    int apiVersion();

    VmStatus status();

    /**
     * Starts the container. False, and nothing changes, if a container is
     * already running or `containerId` does not exist.
     */
    boolean start(String containerId, boolean gpu);

    /**
     * False if this slot's process has loaded the other renderer (the
     * phone's GPU, SwiftShader) than such a start wants: a process keeps
     * the first one it loads.
     */
    boolean rendererFits(String containerId, boolean gpu);

    void stop();

    /** Called at once with the current status, then on every change. */
    void addCallback(IVmCallback callback);

    void removeCallback(IVmCallback callback);

    /**
     * GPU mode: shows the guest on `surface`, which is `width` x `height`
     * pixels, its frame turned clockwise by `rotation` degrees (0, 90, 180
     * or 270; display-input.md section 11), in place of any surface shown
     * before. Returns a token for detachSurface, or 0 without a
     * GPU-rendered guest.
     */
    int attachSurface(in Surface surface, int width, int height, int rotation);

    /**
     * Stops showing the surface attached with `token`, if it is still the
     * one shown: the display that opened over the home screen's preview
     * attaches before the preview lets go of its own.
     */
    void detachSurface(int token);

    /** The phone's clipboard text, for the guest (clipboard-keyboard.md). */
    void offerClipboard(String text);

    // ROMs and containers (cards K4, K5). One job at a time, run in the
    // foreground; progress and the end arrive through IVmCallback.onJob.
    // Each returns false, starting nothing, while another job runs or the
    // arguments are unusable.

    /** Imports the ROM package read from pkg (size bytes, or 0). */
    boolean importRom(in ParcelFileDescriptor pkg, long size, boolean allowUnsigned);

    /** Downloads a ROM package (https only) and imports it. */
    boolean downloadRom(String url, boolean allowUnsigned);

    /**
     * Makes a container called `name` from an installed ROM, with a screen
     * of `width` x `height` pixels at `dpi` (card K8).
     */
    boolean createContainer(String romId, String name, int width, int height, int dpi);

    /** Deletes a container that is not running. */
    boolean deleteContainer(String containerId);

    /** Deletes an installed ROM; containers made from it stay. */
    boolean deleteRom(String romId);

    JobStatus job();

    /**
     * This slot's process id and its memory (PSS, in KB), for VmStats: a
     * release build's processes are hidden from each other in /proc.
     */
    int pid();
    long memoryKb();
}
package org.nestbox.app.ipc;

import org.nestbox.app.ipc.JobStatus;
import org.nestbox.app.ipc.VmStatus;

/** Status changes, from the :vm process to the UI (host-ipc.md section 4). */
oneway interface IVmCallback {
    void onStatus(in VmStatus status);

    /** A job's progress or end (IVmService.importRom and the others). */
    void onJob(in JobStatus job);
}

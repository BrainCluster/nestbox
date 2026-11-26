package org.nestbox.app.ipc;

/**
 * A long job in the :vm process: importing a ROM, making or deleting a
 * container (docs/specs/host-ipc.md section 4.1).
 */
parcelable JobStatus {
    /** NONE 0, IMPORT_ROM 1, CREATE_CONTAINER 2, DELETE_CONTAINER 3, DELETE_ROM 4. */
    int kind;
    /** IDLE 0, RUNNING 1, DONE 2, FAILED 3, NEEDS_CONFIRMATION 4 (an unsigned ROM). */
    int state;
    /** The ROM or container the job is about, once known. */
    @nullable String target;
    /** Bytes done and in all; total 0 when unknown. */
    long done;
    long total;
    /** What to tell the user when it ends. */
    @nullable String message;
}

package org.nestbox.app.ipc;

/** Where the guest is (docs/specs/host-ipc.md section 4). */
parcelable VmStatus {
    /** STOPPED 0, STARTING 1, RUNNING 2, STOPPING 3 (host-ipc.md section 3). */
    int state;
    /** The running container, or the last one that ran. */
    @nullable String containerId;
    /** The guest renders with the phone's GPU. */
    boolean gpu;
    /** The host renderer draws the guest's frames (the phone's GPU or SwiftShader's CPU). */
    boolean rendered;
    /** STOPPED after a failure: what happened. */
    @nullable String error;
    /** The guest's display mode in pixels; 0 while stopped. */
    int width;
    int height;
}

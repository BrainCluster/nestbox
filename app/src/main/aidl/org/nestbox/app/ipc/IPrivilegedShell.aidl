package org.nestbox.app.ipc;

// Card K6: a shell running as the `shell` user, started by Shizuku
// (ShizukuShellService). Only the phone check uses it.
interface IPrivilegedShell {
    // Shizuku calls this transaction code to end the service.
    void destroy() = 16777114;

    // Runs `sh -c command`. The first line of the result is the exit code,
    // the rest is the command's output (stdout and stderr).
    String run(String command) = 1;
}

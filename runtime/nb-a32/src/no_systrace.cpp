// While the phone records a system trace, the C library linked into nb-a32
// opens the kernel's trace_marker to log its own events. That descriptor
// would show up in the guest's process: the guest's zygote checks each one
// it passes to a child, an app may not stat this one, and the zygote aborted
// again and again (a phone that never finishes starting). So it is not
// opened; the library then logs nothing. Linked with --wrap=__open_2, which
// is how the library opens it.
#include <errno.h>
#include <string.h>

extern "C" int __real___open_2(const char* path, int flags);

extern "C" int __wrap___open_2(const char* path, int flags) {
    const char* leaf = strrchr(path, '/');
    if (leaf && !strcmp(leaf, "/trace_marker")) {
        errno = ENOENT;
        return -1;
    }
    return __real___open_2(path, flags);
}

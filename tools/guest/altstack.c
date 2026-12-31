// The alternate signal stack, set with the syscall itself as Go's runtime
// does: the shim answers it from a signal handler, whose return makes the
// kernel set the stack of before again. `nb.py guest cprog altstack`.
#include <errno.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <unistd.h>

static int n, bad;
static void ok(int cond, const char* what) {
    printf("%sok %d - %s\n", cond ? "" : "not ", ++n, what);
    if (!cond) bad = 1;
}

static long alt(const stack_t* new, stack_t* old) { return syscall(__NR_sigaltstack, new, old); }

static uintptr_t handler_sp;
static int handler_flags, handler_refused, handler_inside;
static void on_usr1(int sig) {
    stack_t cur = {0};
    (void)sig;
    alt(NULL, &cur);
    handler_flags = cur.ss_flags;
    stack_t off = {.ss_flags = SS_DISABLE};
    handler_refused = cur.ss_flags & SS_ONSTACK && alt(&off, NULL) == -1 && errno == EPERM;
    handler_sp = (uintptr_t)__builtin_frame_address(0);
    handler_inside = handler_sp - (uintptr_t)cur.ss_sp < cur.ss_size;
}

// Whether the handler runs on the alternate stack, away from this one.
static int elsewhere(void) {
    uintptr_t here = (uintptr_t)__builtin_frame_address(0);
    handler_sp = 0;
    raise(SIGUSR1);
    return handler_sp && (handler_sp > here || here - handler_sp > 64 * 1024);
}

static void size(size_t bytes, const char* what) {
    char text[80];
    stack_t cur = {0}, s = {.ss_sp = malloc(bytes), .ss_size = bytes};
    snprintf(text, sizeof text, "%s: set", what);
    ok(alt(&s, NULL) == 0, text);
    snprintf(text, sizeof text, "%s: the query gives it back", what);
    ok(alt(NULL, &cur) == 0 && cur.ss_sp == s.ss_sp && cur.ss_size == bytes && cur.ss_flags == 0, text);
    snprintf(text, sizeof text, "%s: a handler runs on it", what);
    ok(elsewhere(), text);
    snprintf(text, sizeof text, "%s: the handler is told so", what);
    ok(handler_flags == SS_ONSTACK && handler_inside, text);
    snprintf(text, sizeof text, "%s: the handler cannot change it", what);
    ok(handler_refused, text);
}

int main(void) {
    struct sigaction sa = {.sa_handler = on_usr1, .sa_flags = SA_ONSTACK};
    stack_t off = {.ss_flags = SS_DISABLE}, cur = {0};
    sigaction(SIGUSR1, &sa, NULL);
    sigset_t usr1;  // the app that starts this has it blocked
    sigemptyset(&usr1);
    sigaddset(&usr1, SIGUSR1);
    sigprocmask(SIG_UNBLOCK, &usr1, NULL);
    size(16 * 1024, "16 KiB");
    size(32 * 1024, "32 KiB (Go's)");
    size(256 * 1024, "256 KiB");
    size(16 * 1024, "16 KiB again");
    ok(alt(&off, NULL) == 0 && alt(NULL, &cur) == 0 && (cur.ss_flags & SS_DISABLE), "disabled");
    ok(!elsewhere() && (handler_flags & SS_DISABLE), "a handler runs on the ordinary stack");
    printf("1..%d\n", n);
    return bad;
}

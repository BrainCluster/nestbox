// One code cache for all threads (docs/specs/arm32-translation.md 9.10):
// threads run small functions while another rewrites them, and the process
// forks meanwhile. A function called after its new version was published must
// give the new value, and nothing may hang.
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

#define FUNCS 512
#define READERS 6
#define CHANGES 3000

typedef int (*fn)(void);
static uint32_t* code;  // four words a function
static atomic_int version[FUNCS];
static atomic_int stop, wrong;
static atomic_long calls;

// movw r0, #v; bx lr
static void put(int i, int v) {
    code[4 * i] = 0xe3000000u | (v & 0xfff) | ((v & 0xf000) << 4);
    code[4 * i + 1] = 0xe12fff1e;
    __builtin___clear_cache((char*)&code[4 * i], (char*)&code[4 * i + 2]);
}

static void* reader(void* arg) {
    unsigned x = (unsigned)(uintptr_t)arg * 7919 + 1;
    long n = 0;
    while (!atomic_load(&stop)) {
        x = x * 1103515245 + 12345;
        int i = (x >> 16) % FUNCS;
        int before = atomic_load_explicit(&version[i], memory_order_acquire);
        // Odd: being rewritten.
        if (before & 1) continue;
        int got = ((fn)&code[4 * i])();
        int after = atomic_load_explicit(&version[i], memory_order_acquire);
        if (before == after && got != before / 2) atomic_fetch_add(&wrong, 1);
        n++;
    }
    atomic_fetch_add(&calls, n);
    return NULL;
}

static void* writer(void* arg) {
    (void)arg;
    unsigned x = 1;
    for (int k = 0; k < CHANGES; k++) {
        x = x * 1103515245 + 12345;
        int i = (x >> 16) % FUNCS;
        int v = atomic_load(&version[i]);
        atomic_store(&version[i], v + 1);
        put(i, v / 2 + 1);
        atomic_store(&version[i], v + 2);
    }
    return NULL;
}

int main(void) {
    code = mmap(NULL, FUNCS * 16, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (code == MAP_FAILED) return perror("mmap"), 1;
    for (int i = 0; i < FUNCS; i++) put(i, 0);
    pthread_t r[READERS], w;
    for (int i = 0; i < READERS; i++) pthread_create(&r[i], NULL, reader, (void*)(uintptr_t)(i + 1));
    pthread_create(&w, NULL, writer, NULL);
    // Children of a process whose other threads translate, change and fault.
    int bad = 0;
    for (int k = 0; k < 40; k++) {
        pid_t pid = fork();
        if (pid == 0) {
            alarm(10);
            int ok = 1;
            for (int i = 0; i < FUNCS; i++) {
                int v = atomic_load(&version[i]);
                if (!(v & 1) && ((fn)&code[4 * i])() != v / 2) ok = 0;
            }
            put(0, 77);
            _exit(ok && ((fn)&code[0])() == 77 ? 0 : 1);
        }
        int st = 0;
        if (waitpid(pid, &st, 0) != pid || st != 0) bad++;
    }
    pthread_join(w, NULL);
    atomic_store(&stop, 1);
    for (int i = 0; i < READERS; i++) pthread_join(r[i], NULL);
    int last = 0;
    for (int i = 0; i < FUNCS; i++) last += ((fn)&code[4 * i])() != atomic_load(&version[i]) / 2;
    printf("stale calls: %s\n", atomic_load(&wrong) ? "FAIL" : "none");
    printf("children: %s\n", bad ? "FAIL" : "all right");
    printf("last versions: %s\n", last ? "FAIL" : "all right");
    printf("ran: %s\n", atomic_load(&calls) > 1000 ? "yes" : "FAIL");
    return 0;
}

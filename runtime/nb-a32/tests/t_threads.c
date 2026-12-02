// Cards Y4 and Y2: threads, futexes, TLS, exclusive accesses, code written
// at run time (cacheflush) and the kernel's helper page.
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <unistd.h>

#define CHECK(name, cond) printf("%-40s %s\n", name, (cond) ? "ok" : "FAIL")

static __thread int tls_value = 7;
static pthread_mutex_t mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cv = PTHREAD_COND_INITIALIZER;
static int counter, ready;
static atomic_int acounter;
static volatile int sig_tid;

static void* worker(void* arg) {
    int id = (int)(intptr_t)arg;
    tls_value = id;
    for (int i = 0; i < 20000; i++) {
        pthread_mutex_lock(&mu);
        counter++;
        pthread_mutex_unlock(&mu);
        atomic_fetch_add(&acounter, 1);
    }
    return (void*)(intptr_t)(tls_value * 10);
}

static void* waiter(void* arg) {
    (void)arg;
    pthread_mutex_lock(&mu);
    while (!ready) pthread_cond_wait(&cv, &mu);
    pthread_mutex_unlock(&mu);
    return (void*)(intptr_t)gettid();
}

// A robust futex list as the kernel walks it at thread exit (bionic has no
// robust mutexes; the list is set up by hand). The lock word is the owner's
// tid; after the owner exits it must read FUTEX_OWNER_DIED.
struct robust_entry {
    struct robust_entry* next;
    int lock;
};
static struct {
    struct robust_entry* next;
    long offset;
    struct robust_entry* pending;
} robust_head;
static struct robust_entry robust_e;
static void* die_holding(void* arg) {
    (void)arg;
    robust_e.lock = gettid();
    robust_e.next = (struct robust_entry*)&robust_head;
    robust_head.next = &robust_e;
    robust_head.offset = (long)offsetof(struct robust_entry, lock);
    robust_head.pending = NULL;
    syscall(SYS_set_robust_list, &robust_head, sizeof robust_head);
    return NULL;  // exits owning it
}

static void on_usr1(int sig) { (void)sig; sig_tid = gettid(); }
static void* sleeper(void* arg) {
    *(volatile int*)arg = gettid();
    for (int i = 0; i < 200 && !sig_tid; i++) usleep(10000);
    return NULL;
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    enum { N = 8 };
    pthread_t th[N];
    for (int i = 0; i < N; i++) pthread_create(&th[i], NULL, worker, (void*)(intptr_t)(i + 1));
    int joined_ok = 1;
    for (int i = 0; i < N; i++) {
        void* r;
        pthread_join(th[i], &r);
        if ((intptr_t)r != (i + 1) * 10) joined_ok = 0;
    }
    CHECK("threads join with their results", joined_ok);
    CHECK("TLS per thread", tls_value == 7);
    CHECK("mutex counter", counter == N * 20000);
    CHECK("atomic counter (ldrex/strex)", atomic_load(&acounter) == N * 20000);

    pthread_t w;
    pthread_create(&w, NULL, waiter, NULL);
    usleep(50000);
    pthread_mutex_lock(&mu);
    ready = 1;
    pthread_cond_broadcast(&cv);
    pthread_mutex_unlock(&mu);
    void* wt;
    pthread_join(w, &wt);
    CHECK("condition variable", (intptr_t)wt > 0 && (intptr_t)wt != gettid());

    pthread_t d;
    pthread_create(&d, NULL, die_holding, NULL);
    pthread_join(d, NULL);
    CHECK("robust list: owner died", (robust_e.lock & 0x40000000) && !(robust_e.lock & 0x3fffffff));

    signal(SIGUSR1, on_usr1);
    volatile int stid = 0;
    pthread_t s;
    pthread_create(&s, NULL, sleeper, (void*)&stid);
    while (!stid) usleep(1000);
    pthread_kill(s, SIGUSR1);
    pthread_join(s, NULL);
    CHECK("pthread_kill reaches that thread", sig_tid == stid);

    // Many short threads (ids, stacks and Jits come and go).
    int many_ok = 1;
    for (int round = 0; round < 10; round++) {
        pthread_t m[20];
        for (int i = 0; i < 20; i++) pthread_create(&m[i], NULL, worker, (void*)(intptr_t)1);
        for (int i = 0; i < 20; i++) {
            void* r;
            pthread_join(m[i], &r);
            if ((intptr_t)r != 10) many_ok = 0;
        }
    }
    CHECK("200 short threads", many_ok);

    // Code written at run time: Thumb "movs r0, #N; bx lr", rewritten and
    // flushed; the second call must see the new code.
    uint16_t* code = mmap(NULL, 4096, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    code[0] = 0x2000 | 11;
    code[1] = 0x4770;
    __builtin___clear_cache((char*)code, (char*)code + 4);
    int (*fn)(void) = (int (*)(void))((uintptr_t)code | 1);
    int first = fn();
    code[0] = 0x2000 | 22;
    __builtin___clear_cache((char*)code, (char*)code + 4);
    int second = fn();
    CHECK("cacheflush: new code runs", first == 11 && second == 22);

    // The kernel helper page.
    typedef void* (*get_tls_t)(void);
    typedef int (*cmpxchg_t)(int, int, volatile int*);
    void* tp;
    __asm__ volatile("mrc p15, 0, %0, c13, c0, 3" : "=r"(tp));
    CHECK("__kuser_get_tls", ((get_tls_t)0xffff0fe0)() == tp);
    volatile int x = 5;
    int ok1 = ((cmpxchg_t)0xffff0fc0)(5, 9, &x) == 0 && x == 9;
    int ok2 = ((cmpxchg_t)0xffff0fc0)(5, 1, &x) != 0 && x == 9;
    CHECK("__kuser_cmpxchg", ok1 && ok2);
    CHECK("__kuser_helper_version", *(volatile int*)0xffff0ffc >= 2);

    // The main thread's stack, as ART asks for it: bionic takes startstack
    // from /proc/self/stat and looks it up in /proc/self/maps.
    pthread_attr_t at;
    void* base = NULL;
    size_t size = 0;
    int got = pthread_getattr_np(pthread_self(), &at) == 0 && pthread_attr_getstack(&at, &base, &size) == 0;
    volatile char here = 0;
    CHECK("main thread stack holds a local",
          got && (uintptr_t)&here >= (uintptr_t)base && (uintptr_t)&here < (uintptr_t)base + size);
    return 0;
}

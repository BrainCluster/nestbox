// VFP short vectors (FPSCR.LEN): ARMv6 code of Android 2's time does four
// additions with one instruction. 64-bit ARM processors no longer have them.
// The shim rewrites such code when an app's library is mapped (nb-shim's
// vfpvec.rs), so this writes the code into a file and maps that.
// `nb.py guest cprog vfpvec --arm32`.
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

static int n, bad;
static void ok(int cond, const char* what) {
    printf("%sok %d - %s\n", cond ? "" : "not ", ++n, what);
    if (!cond) bad = 1;
}

__attribute__((naked, target("arm"), noinline)) static uint32_t vec(const float* a, const float* b, float* out) {
    __asm__(
        "vpush {s16-s23}\n"
        "vldmia r0, {s8-s11}\n"
        "vldmia r1, {s16-s19}\n"
        "vmrs r3, fpscr\n"
        "orr r12, r3, #0x30000\n"  // LEN 4, STRIDE 1
        "vmsr fpscr, r12\n"
        "vadd.f32 s8, s8, s16\n"   // vector + vector
        "vmul.f32 s8, s8, s0\n"    // vector * scalar (bank 0)
        "vmrs r0, fpscr\n"
        "vmsr fpscr, r3\n"
        "vstmia r2, {s8-s11}\n"
        "vpop {s16-s23}\n"
        "bx lr\n");
}

typedef uint32_t (*vec_fn)(const float*, const float*, float*);

static int works(vec_fn f, const char* name) {
    static const float a[4] = {1, 2, 3, 4}, b[4] = {10, 20, 30, 40};
    float out[4];
    __asm__ volatile("vmov.f32 s0, #2.0" ::: "s0");
    uint32_t fpscr = f(a, b, out);
    printf("# %s: FPSCR 0x%08x, result %g %g %g %g\n", name, fpscr, out[0], out[1], out[2], out[3]);
    return out[0] == 22 && out[1] == 44 && out[2] == 66 && out[3] == 88;
}

int main(void) {
    static uint8_t page[8192];
    const char* path = "/data/vfpvec.so";
    // The code starts 8 bytes before a page's end, so it crosses into the next.
    memcpy(page + 4096 - 8, (const void*)(uintptr_t)vec, 64);
    int fd = open(path, O_CREAT | O_TRUNC | O_RDWR, 0644);
    ok(fd >= 0 && write(fd, page, sizeof(page)) == sizeof(page), "the library is written");
    uint8_t* m = mmap(NULL, sizeof(page), PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, 0);
    ok(m != MAP_FAILED, "and mapped");
    works(vec, "this program's own code");
    ok(m != MAP_FAILED && works((vec_fn)(uintptr_t)(m + 4096 - 8), "the library's"),
       "one instruction works on four numbers");
    uint8_t same[8192];
    ok(pread(fd, same, sizeof(same), 0) == sizeof(same) && !memcmp(same, page, sizeof(same)),
       "the file is as it was");
    close(fd);
    unlink(path);
    printf("1..%d\n", n);
    return bad;
}

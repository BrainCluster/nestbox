// The FPSCR's rounding, flush-to-zero and default-NaN modes, for VFP code
// (which follows them) and NEON code (which does not), mixed in one block,
// across blocks, calls, syscalls and signal handlers.
#include <arm_neon.h>
#include <math.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

#define NI __attribute__((noinline))

static void set(uint32_t v) { __asm__ volatile("vmsr fpscr, %0" ::"r"(v)); }
static uint32_t get(void) {
    uint32_t v;
    __asm__ volatile("vmrs %0, fpscr" : "=r"(v));
    return v;
}
static uint32_t bits(float f) {
    uint32_t v;
    memcpy(&v, &f, 4);
    return v;
}
static float from(uint32_t v) {
    float f;
    memcpy(&f, &v, 4);
    return f;
}

NI static float sdiv(float a, float b) {
    float r;
    __asm__ volatile("vdiv.f32 %0, %1, %2" : "=t"(r) : "t"(a), "t"(b));
    return r;
}
NI static float sadd(float a, float b) {
    float r;
    __asm__ volatile("vadd.f32 %0, %1, %2" : "=t"(r) : "t"(a), "t"(b));
    return r;
}
NI static uint32_t dmul(double a, double b) {
    double r;
    uint64_t v;
    __asm__ volatile("vmul.f64 %P0, %P1, %P2" : "=w"(r) : "w"(a), "w"(b));
    memcpy(&v, &r, 8);
    return (uint32_t)v ^ (uint32_t)(v >> 32);
}
NI static uint32_t vadd(float a, float b) {
    float32x4_t r;
    __asm__ volatile("vadd.f32 %q0, %q1, %q2" : "=w"(r) : "w"(vdupq_n_f32(a)), "w"(vdupq_n_f32(b)));
    return vgetq_lane_u32(vreinterpretq_u32_f32(r), 2);
}
// VFP, NEON and VFP again in one block
NI static void mixed(float a, float b, uint32_t* out) {
    float x, y;
    float32x2_t v;
    __asm__ volatile(
        "vdiv.f32 %0, %3, %4\n vadd.f32 %P2, %P5, %P6\n vadd.f32 %1, %3, %4\n"
        : "=&t"(x), "=&t"(y), "=&w"(v)
        : "t"(a), "t"(b), "w"(vdup_n_f32(a)), "w"(vdup_n_f32(b)));
    out[0] = bits(x), out[1] = bits(y), out[2] = vget_lane_u32(vreinterpret_u32_f32(v), 0);
}
// the mode changed inside a function, between two operations
NI static uint32_t switched(float a, float b, uint32_t mode) {
    float x, y;
    __asm__ volatile("vdiv.f32 %0, %2, %3\n vmsr fpscr, %4\n vdiv.f32 %1, %2, %3\n" : "=&t"(x), "=&t"(y) : "t"(a), "t"(b), "r"(mode));
    return bits(x) * 31 + bits(y);
}
NI static uint32_t conv(float a) {
    float r;
    int32_t i, z;
    __asm__ volatile("vcvtr.s32.f32 %0, %1" : "=t"(r) : "t"(a));
    i = (int32_t)bits(r);
    __asm__ volatile("vcvt.s32.f32 %0, %1" : "=t"(r) : "t"(a));
    z = (int32_t)bits(r);
    __asm__ volatile("vcvt.f32.s32 %0, %1" : "=t"(r) : "t"(from(16777219)));
    return (uint32_t)i * 7 + (uint32_t)z * 1001 + bits(r);
}

static volatile uint32_t in_handler[3];
static void handler(int sig) {
    (void)sig;
    in_handler[0] = get() & 0x07C00000;
    in_handler[1] = bits(sdiv(1, 3));
    set(0x00800000);  // round down, in here only
    in_handler[2] = bits(sdiv(2, 3));
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    signal(SIGUSR1, handler);
    const float tiny = from(0x00000123), nan1 = from(0x7F812345);
    for (uint32_t m = 0; m < 16; m++) {
        uint32_t mode = m << 22, o[3], q[12];  // RMode, FZ, DN
        set(mode);
        q[0] = bits(sdiv(1, 3)), q[1] = vadd(1, 3e-8f), q[2] = bits(sdiv(-1, 3)), q[3] = bits(sadd(1, 3e-8f));
        q[4] = dmul(1.1, 1.3), q[5] = bits(sadd(tiny, tiny)), q[6] = vadd(tiny, tiny), q[7] = bits(sadd(nan1, 1));
        q[8] = vadd(nan1, 1), q[9] = conv(2.5f), q[10] = conv(-3.5f);
        mixed(1, 3e-8f, o);
        uint32_t sum = 0;
        for (int i = 1; i < 300; i++) sum = sum * 33 + bits(sdiv(i, 7)) + vadd(i, 1e-7f) + bits(sadd(i, 1e-7f));
        uint32_t flags = get();
        set(mode);
        getppid();
        kill(getpid(), SIGUSR1);
        q[11] = bits(sdiv(1, 3));
        uint32_t after = get() & 0x07C00000;
        uint32_t sw = switched(1, 3, (mode + 0x00400000) & 0x07C00000), sw2 = bits(sdiv(1, 3));
        set(0);
        printf("mode %2u:", m);
        for (int i = 0; i < 12; i++) printf(" %08x", q[i]);
        printf(" | %08x %08x %08x | %08x flags %08x | handler %08x %08x %08x after %08x | %08x %08x\n", o[0], o[1], o[2], sum,
               flags, in_handler[0], in_handler[1], in_handler[2], after, sw, sw2);
    }
    return 0;
}

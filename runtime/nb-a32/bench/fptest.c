// Card Y0: float operations whose exact results show a translation
// difference. Compare the output of a native 32-bit run with nb-a32's.
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static uint32_t bits(float f) { uint32_t u; memcpy(&u, &f, 4); return u; }

__attribute__((noinline)) float mla(float d, float n, float m) { return d + n * m; }
__attribute__((noinline)) float add(float a, float b) { return a + b; }
__attribute__((noinline)) float mul(float a, float b) { return a * b; }
__attribute__((noinline)) float u2f(uint32_t u) { return (float)u; }

#include <stdlib.h>
static float matmul(int n, int stage) {
    float* a = malloc(n * n * sizeof(float));
    float* b = malloc(n * n * sizeof(float));
    float* c = calloc(n * n, sizeof(float));
    for (int i = 0; i < n * n; i++) {
        a[i] = (i % 7) * 0.5f;
        b[i] = (i % 5) * 0.25f;
    }
    float s = 0;
    if (stage == 0) {
        for (int i = 0; i < n * n; i++) s += a[i] + b[i];
    } else {
        for (int i = 0; i < n; i++)
            for (int k = 0; k < n; k++) {
                float v = a[i * n + k];
                for (int j = 0; j < n; j++) c[i * n + j] += v * b[k * n + j];
            }
        for (int i = 0; i < n * n; i++) s += c[i];
    }
    free(a);
    free(b);
    free(c);
    return s;
}

int main(void) {
    for (int n = 4; n <= 256; n *= 4)
        printf("matmul n=%3d init %08x full %08x\n", n, bits(matmul(n, 0)), bits(matmul(n, 1)));
    volatile float big = 16777216.0f;
    printf("add big+1    %08x\n", bits(add(big, 1.0f)));
    printf("add big+3    %08x\n", bits(add(big, 3.0f)));
    printf("mla 1e8 rnd  %08x\n", bits(mla(100000000.0f, 3.0f, 1.0f)));
    printf("mla fused?   %08x\n", bits(mla(-1.0f, 1.0000001f, 1.0000001f)));
    printf("mul 1/3*3    %08x\n", bits(mul(1.0f / 3.0f, 3.0f)));
    printf("u2f 2^24+1   %08x\n", bits(u2f(16777217u)));
    printf("u2f max      %08x\n", bits(u2f(0xFFFFFFFFu)));
    float s = 0;
    for (int i = 0; i < 100000; i++) s = add(s, (float)(i % 7) * 37.25f);
    printf("sum loop     %08x\n", bits(s));
    float acc = 0;
    for (int i = 0; i < 100000; i++) acc += (float)(i % 7) * 37.25f;
    printf("sum inline   %08x\n", bits(acc));
    return 0;
}

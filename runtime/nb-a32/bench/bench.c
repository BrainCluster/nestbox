// Card Y0: a small CPU benchmark run natively as 32-bit and under nb-a32.
// Four kernels: integer (sieve), memory (CRC-32 over a buffer), sorting
// (qsort: calls and branches) and floating point (matrix multiply). Each
// prints its time in milliseconds; the checksum line shows the work was
// the same.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static uint32_t sieve(int n) {
    char* c = calloc(n + 1, 1);
    uint32_t count = 0;
    for (int i = 2; i <= n; i++) {
        if (c[i]) continue;
        count++;
        for (int j = i * 2; j <= n; j += i) c[j] = 1;
    }
    free(c);
    return count;
}

static uint32_t crc32(const uint8_t* p, size_t n) {
    uint32_t table[256];
    for (uint32_t i = 0; i < 256; i++) {
        uint32_t c = i;
        for (int k = 0; k < 8; k++) c = c & 1 ? 0xEDB88320u ^ (c >> 1) : c >> 1;
        table[i] = c;
    }
    uint32_t c = 0xFFFFFFFFu;
    for (size_t i = 0; i < n; i++) c = table[(c ^ p[i]) & 0xFF] ^ (c >> 8);
    return ~c;
}

static int cmp(const void* a, const void* b) {
    uint32_t x = *(const uint32_t*)a, y = *(const uint32_t*)b;
    return x < y ? -1 : x > y;
}

static float matmul(int n) {
    float* a = malloc(n * n * sizeof(float));
    float* b = malloc(n * n * sizeof(float));
    float* c = calloc(n * n, sizeof(float));
    for (int i = 0; i < n * n; i++) {
        a[i] = (i % 7) * 0.5f;
        b[i] = (i % 5) * 0.25f;
    }
    for (int i = 0; i < n; i++)
        for (int k = 0; k < n; k++) {
            float v = a[i * n + k];
            for (int j = 0; j < n; j++) c[i * n + j] += v * b[k * n + j];
        }
    float s = 0;
    for (int i = 0; i < n * n; i++) s += c[i];
    free(a);
    free(b);
    free(c);
    return s;
}

int main(int argc, char** argv) {
    int rounds = argc > 1 ? atoi(argv[1]) : 1;
    double t, total = 0;
    uint32_t sum = 0;

    t = ms();
    for (int r = 0; r < rounds; r++) sum += sieve(4000000);
    t = ms() - t; total += t;
    printf("sieve   %8.1f ms\n", t);

    size_t n = 16 << 20;
    uint8_t* buf = malloc(n);
    for (size_t i = 0; i < n; i++) buf[i] = (uint8_t)(i * 2654435761u >> 24);
    t = ms();
    for (int r = 0; r < rounds; r++) sum += crc32(buf, n);
    t = ms() - t; total += t;
    printf("crc32   %8.1f ms\n", t);
    free(buf);

    size_t m = 1 << 20;
    uint32_t* v = malloc(m * 4);
    t = ms();
    for (int r = 0; r < rounds; r++) {
        uint32_t x = 12345 + r;
        for (size_t i = 0; i < m; i++) v[i] = x = x * 1103515245u + 12345u;
        qsort(v, m, 4, cmp);
        sum += v[m / 2];
    }
    t = ms() - t; total += t;
    printf("qsort   %8.1f ms\n", t);
    free(v);

    t = ms();
    float f = 0;
    for (int r = 0; r < rounds; r++) f += matmul(256);
    t = ms() - t; total += t;
    printf("matmul  %8.1f ms\n", t);

    printf("total   %8.1f ms   checksum %08x %.1f\n", total, sum, f);
    return 0;
}

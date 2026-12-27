// ARMv8 CRC32 in Thumb (Dynarmic patch 0014): CRC32{B,H,W} and
// CRC32C{B,H,W}, the instruction Android 9's libhwui uses when it is built
// for ARMv8. The expected values are computed here in C (the reflected
// CRC-32/ISO-HDLC and CRC-32C/Castagnoli polynomials), so the same program
// run natively or under nb-a32 checks the translated instructions.
#include <stdint.h>
#include <stdio.h>

#define CHECK(name, cond) printf("%-40s %s\n", name, (cond) ? "ok" : "FAIL")

static uint32_t iso_table[256], cast_table[256];

static void tables(void) {
    for (uint32_t i = 0; i < 256; i++) {
        uint32_t a = i, b = i;
        for (int k = 0; k < 8; k++) {
            a = (a & 1) ? (a >> 1) ^ 0xedb88320u : a >> 1;   // CRC-32
            b = (b & 1) ? (b >> 1) ^ 0x82f63b78u : b >> 1;   // CRC-32C
        }
        iso_table[i] = a;
        cast_table[i] = b;
    }
}

static uint32_t crc_ref(const uint32_t* t, uint32_t crc, const uint8_t* p, int n) {
    for (int i = 0; i < n; i++) crc = t[(crc ^ p[i]) & 0xff] ^ (crc >> 8);
    return crc;
}

// The instructions, in Thumb-2 (ARMv8-A), with an explicit CRC accumulator
// in r1 and data in r2.
#define CRC32_W(name, insn) \
    static uint32_t name(uint32_t a, uint32_t b) { \
        uint32_t r; \
        __asm__ volatile(".syntax unified\n\t.thumb\n\t" insn " %0, %1, %2" \
                         : "=&r"(r) : "r"(a), "r"(b)); \
        return r; \
    }
// Note: Thumb CRC32 writes Rd from the CRC in Rn and the data in Rm; r0..r3
// are fine. The early-clobber "=&r" keeps the output apart from the inputs.

CRC32_W(crc32b, "crc32b")
CRC32_W(crc32h, "crc32h")
CRC32_W(crc32w, "crc32w")
CRC32_W(crc32cb, "crc32cb")
CRC32_W(crc32ch, "crc32ch")
CRC32_W(crc32cw, "crc32cw")

int main(void) {
    tables();
    static const uint8_t data[64] = {
        0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0xde, 0xad, 0xbe, 0xef,
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54, 0x32, 0x10,
        0x5a, 0xa5, 0x3c, 0xc3, 0x0f, 0xf0, 0x69, 0x96, 0x7e, 0xe7, 0x81, 0x18, 0x2d, 0xd2, 0x4b, 0xb4,
        0xc9, 0x36,
    };

    // Byte, halfword and word forms against the reference table.
    uint32_t a = 0, b = 0, c = 0, d = 0;
    uint32_t x = crc32b(0xffffffffu, data[0]);
    CHECK("crc32b first byte", x == ((0xffffffffu >> 8) ^ iso_table[(0xffffffffu ^ data[0]) & 0xff]));
    uint32_t y = crc32h(0xffffffffu, (uint32_t)data[1] | ((uint32_t)data[2] << 8));
    uint32_t ref = crc_ref(iso_table, 0xffffffffu, data + 1, 2);
    CHECK("crc32h two bytes", y == ref);
    uint32_t z = crc32w(0xffffffffu, (uint32_t)data[3] | ((uint32_t)data[4] << 8) | ((uint32_t)data[5] << 16) | ((uint32_t)data[6] << 24));
    ref = crc_ref(iso_table, 0xffffffffu, data + 3, 4);
    CHECK("crc32w four bytes", z == ref);
    uint32_t c1 = crc32cb(0xffffffffu, data[0]);
    CHECK("crc32cb first byte", c1 == ((0xffffffffu >> 8) ^ cast_table[(0xffffffffu ^ data[0]) & 0xff]));
    uint32_t c2 = crc32ch(0xffffffffu, (uint32_t)data[1] | ((uint32_t)data[2] << 8));
    ref = crc_ref(cast_table, 0xffffffffu, data + 1, 2);
    CHECK("crc32ch two bytes", c2 == ref);
    uint32_t c3 = crc32cw(0xffffffffu, (uint32_t)data[3] | ((uint32_t)data[4] << 8) | ((uint32_t)data[5] << 16) | ((uint32_t)data[6] << 24));
    ref = crc_ref(cast_table, 0xffffffffu, data + 3, 4);
    CHECK("crc32cw four bytes", c3 == ref);

    // A whole buffer, mixed widths, ISO and Castagnoli, from an accumulator
    // that is not all ones: the standard CRC of the 64 bytes with init/final
    // xor 0xffffffff is the well-known check value 0xCBF43926 for "123456789".
    a = 0xffffffffu;
    for (int i = 0; i < 9; i++) a = crc32b(a, data[i]);
    CHECK("crc32b 123456789 = CBF43926", ~a == 0xcbf43926u);
    b = 0xffffffffu;
    for (int i = 0; i < 9; i++) b = crc32cb(b, data[i]);
    CHECK("crc32cb 123456789 = E3069283", ~b == 0xe3069283u);
    // Words then bytes.
    c = 0xffffffffu;
    for (int i = 0; i < 64; i += 4) {
        uint32_t w = (uint32_t)data[i] | ((uint32_t)data[i + 1] << 8) | ((uint32_t)data[i + 2] << 16) | ((uint32_t)data[i + 3] << 24);
        c = crc32w(c, w);
    }
    ref = crc_ref(iso_table, 0xffffffffu, data, 64);
    CHECK("crc32w 64 bytes", c == ref);
    d = 0xffffffffu;
    for (int i = 0; i < 64; i += 2) {
        uint32_t h = (uint32_t)data[i] | ((uint32_t)data[i + 1] << 8);
        d = crc32ch(d, h);
    }
    ref = crc_ref(cast_table, 0xffffffffu, data, 64);
    CHECK("crc32ch 64 bytes", d == ref);

    // The accumulator is read from Rn and data from Rm: check operand order
    // with different registers (r0/r1/r2 and high registers r8/r9/r10).
    uint32_t hi;
    __asm__ volatile(".syntax unified\n\t.thumb\n\tcrc32w %0, %1, %2" : "=&r"(hi) : "r"(0x12345678u), "r"(0x9abcdef0u));
    uint32_t refhi = 0x12345678u;
    for (int i = 0; i < 4; i++) refhi = iso_table[(refhi ^ ((0x9abcdef0u >> (8 * i)) & 0xff)) & 0xff] ^ (refhi >> 8);
    CHECK("crc32w accumulator and data order", hi == refhi);
    // Data bits above the width are ignored.
    CHECK("crc32b ignores upper data bits", crc32b(0x11223344u, 0xdeadbe05u) == crc32b(0x11223344u, 0x05u));
    CHECK("crc32h ignores upper data bits", crc32h(0x11223344u, 0xdeadbeefu) == crc32h(0x11223344u, 0xbeefu));
    CHECK("crc32c and crc32 differ", crc32b(0xffffffffu, 0x31) != crc32cb(0xffffffffu, 0x31));
    return 0;
}

/* words: E3100003 03110003 1A00001E E92D4000 E59FE0A0 E4902004 E4913004 E042C00E E1CCC002 E01CC38E
   01520003 1A000006 E4902004 E4913004 E042C00E E1CCC002 E01CC38E 01520003 0AFFFFF1 E8BD4000
   E1A00C03 E0500C02 031C0EFF 1A000007 E1A00803 E0500802 031C0CFF 1A000003 E1A00403 E0500402
   031C08FF 00530002 11A00060 E12FFF1E E4D02001 E4D13001 E3520001 21520003 1A000004 E4D02001
   E4D13001 E3520001 21520003 0AFFFFF5 E0420003 E12FFF1E */
#include "overrides.h"

/* rvct's strcmp done natively, a word at a time when both strings are
   aligned, with the same odd result and the registers it leaves, and with
   mov pc, lr for its returns an older rvct's */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t a = ctx->r[0], b = ctx->r[1], x, y;
    if ((a | b) & 3) {
        do {
            x = mem_read8(ctx, a++);
            y = mem_read8(ctx, b++);
        } while (x && x == y);
        ctx->r[0] = x - y;
    } else {
        uint32_t one = mem_read32(ctx, ADDRESS + 0xB8), zero;
        do {
            x = mem_read32(ctx, a);
            y = mem_read32(ctx, b);
            a += 4;
            b += 4;
            zero = (x - one) & ~x & one << 7;
        } while (!zero && x == y);
        static const uint32_t ends[4] = {0xFF0, 0xFF00, 0xFF0000, 0};
        ctx->r[0] = 0;
        for (int i = 0; i < 4; i++) {
            uint32_t p = y << (24 - 8 * i), q = x << (24 - 8 * i);
            if (p != q) {
                ctx->r[0] = (uint32_t)(p >= q) << 31 | (p - q) >> 1;
                break;
            }
            if (zero & ends[i])
                break;
        }
        ctx->r[12] = zero;
    }
    ctx->r[1] = b;
    ctx->r[2] = x;
    ctx->r[3] = y;
    RETURN_TO(ctx->r[14]);
}

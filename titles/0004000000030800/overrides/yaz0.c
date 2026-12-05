#include "overrides.h"

/* the game's Yaz0 decompressor, (destination, source), the size it wrote
   back in r0 and r2, done natively: the hottest function of the game thread in a race.
   the registers it leaves are the original's, r1 past the source */
RECOMP_OVERRIDE(0x00115E88) {
#ifdef RECOMP_FASTMEM
    uint8_t *const view = RECOMP_VIEW(ctx);
#define READ(address) view[(uint32_t)(address)]
#define WRITE(address, value) (view[(uint32_t)(address)] = (uint8_t)(value))
#else
#define READ(address) mem_read8(ctx, address)
#define WRITE(address, value) mem_write8(ctx, address, value)
#endif
    uint32_t dst = ctx->r[0], src = ctx->r[1], r3 = ctx->r[3], r12 = ctx->r[12];
    uint32_t size = __builtin_bswap32(mem_read32(ctx, src + 4)), left = size;
    uint32_t mask = 0, flags = 0;
    src += 16;
    do {
        mask >>= 1;
        if (!mask) {
            flags = READ(src++);
            mask = 0x80;
        }
        if (flags & mask) {
            r12 = READ(src++);
            WRITE(dst++, r12);
            left--;
            continue;
        }
        uint32_t pair = READ(src) << 8 | READ(src + 1);
        src += 2;
        uint32_t count = pair >> 12;
        r3 = (pair & 0xFFF) + 1;
        count = count ? count + 2 : READ(src++) + 0x12u;
        left -= count;
        do {
            r12 = READ(dst - r3);
            WRITE(dst++, r12);
        } while (--count);
    } while (left);
#undef READ
#undef WRITE
    ctx->r[0] = ctx->r[2] = size;
    ctx->r[1] = src;
    ctx->r[3] = r3;
    ctx->r[12] = r12;
    RETURN_TO(ctx->r[14]);
}

/* words: E92D41F0 E5914004 E0245864 E3C558FF E1A04464 E0244425 E1A02004 E2811010 E3A05000 E3A0EA01
   E24EE001 E1B050A5 1A000001 E4D16001 E3A05080 E1160005 1A000011 E4D13001 E4D17001 E0873403
   E1B07623 E003300E E2833001 E2877002 1A000001 E4D17001 E2877012 E0444007 E750C003 E2577001
   E4C0C001 1AFFFFFB E3540000 1AFFFFE8 EA000003 E4D1C001 E2544001 E4C0C001 1AFFFFE3 E8BD41F0
   E1A00002 E12FFF1E */
#include "overrides.h"

/* a Yaz0 decompressor, (destination, source), the size it wrote back in
   r0 and r2, done natively: Mario Kart 7's and Super Mario 3D Land's, and
   with a rev for the size A Link Between Worlds'.
   the registers it leaves are the original's, r1 past the source */
RECOMP_OVERRIDE(ADDRESS) {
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

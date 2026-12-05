/* words: E92D03F0 E5902000 E5D03003 E5D0C000 E3C224FF E31C000F E1823C03 13A07001 E1A04423 03A07000
   E3540000 E280C004 1A000005 E59C0000 E5DC2003 E28CC004 E3C004FF E1904C02 0A000041 E4DC6001
   E3A08000 E3160080 0A00002A E5DC2000 E3570000 E1A00222 02805003 0A000004 E3500001 0A000027
   E3500000 12805001 0A00002D E4DC0001 E1550004 E4DC2001 81A05004 E1A00E00 E3550000 E1820A20
   E2800001 E0444005 E0410000 0A00000E E3150001 E2400001 E2412001 0A000001 E5F03001 E5E23001
   E1B030A5 0A000005 E5D09001 E2533001 E5C29001 E5F09002 E5E29002 1AFFFFF9 E0811005 E3540000
   0A000017 E2888001 E3580008 E1A06086 BAFFFFD3 EAFFFFD0 E4DC0001 E2444001 E4C10001 EAFFFFF4
   E1A00E02 E5DC2001 E5FC3002 E1A00820 E1800202 E1800223 E2805C01 E2855011 EAFFFFD1 E1A00E02
   E5FC2001 E1A00C20 E1800222 E2805011 EAFFFFCB E8BD03F0 E12FFF1E */
#include "overrides.h"

/* the sdk's LZ10/LZ11 decompressor without checks, (source, destination),
   done natively. it leaves r1 past what it wrote and r12 past what it read,
   the rest its callers don't count on, as it gives nothing back */
RECOMP_OVERRIDE(ADDRESS) {
#ifdef RECOMP_FASTMEM
    uint8_t *const view = RECOMP_VIEW(ctx);
#define READ(address) view[(uint32_t)(address)]
#define WRITE(address, value) (view[(uint32_t)(address)] = (uint8_t)(value))
#else
#define READ(address) mem_read8(ctx, address)
#define WRITE(address, value) mem_write8(ctx, address, value)
#endif
    uint32_t src = ctx->r[0], dst = ctx->r[1], header = mem_read32(ctx, src);
    uint32_t left = header >> 8, wide = header & 0xF;
    src += 4;
    if (!left) {
        left = mem_read32(ctx, src);
        src += 4;
    }
    while (left) {
        uint32_t flags = READ(src++);
        for (int bit = 0; bit < 8 && left; bit++, flags <<= 1) {
            if (!(flags & 0x80)) {
                WRITE(dst++, READ(src++));
                left--;
                continue;
            }
            uint32_t first = READ(src), length = first >> 4;
            if (!wide) {
                length += 3;
            } else if (length == 1) {
                length = ((first & 0xF) << 12 | READ(src + 1) << 4 | READ(src + 2) >> 4) + 0x111;
                src += 2;
            } else if (length == 0) {
                length = ((first & 0xF) << 4 | READ(src + 1) >> 4) + 0x11;
                src += 1;
            } else {
                length += 1;
            }
            uint32_t distance = ((READ(src) & 0xF) << 8 | READ(src + 1)) + 1;
            src += 2;
            if (length > left)
                length = left;
            left -= length;
            for (; length; length--, dst++)
                WRITE(dst, READ(dst - distance));
        }
    }
#undef READ
#undef WRITE
    ctx->r[1] = dst;
    ctx->r[12] = src;
    RETURN_TO(ctx->r[14]);
}

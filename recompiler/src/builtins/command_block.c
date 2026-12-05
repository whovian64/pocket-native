/* words: E3A02003 E3A01000 E1A00000 E3510000 E92D0070 13A02C03 01A02402 E4802004 E59F20BC E3A04000
   E3A0500A E4802004 E59F20B0 E4804004 E3A0C005 E4802004 E59F20A4 E2403004 E25CC001 E5832004
   E5A32008 1AFFFFFB E2053001 E0453003 E59F6088 E080C103 E3A0501E E8AC0050 E3A0000F E24C3004
   E2500001 E5832004 E5A32008 1AFFFFFB E2050001 E0450000 E3510000 E08CC100 E59F0054 13A03002
   03A03000 E48C3004 E3A0501E E8AC0051 E3A0300F E24C0004 E2533001 E5802004 E5A02008 1AFFFFFB
   E2050001 E0450000 E59F2020 E08C0100 E8A00006 E8BD0070 E12FFF1E */
#include "overrides.h"

/* the sdk's fixed 82 word gpu command block at r0, its values from the
   literal pool after it, leaving the registers as it does */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t out = ctx->r[0], l[6], w[82];
    for (int i = 0; i < 6; i++)
        l[i] = mem_read32(ctx, ADDRESS + 0xE4 + 4 * i);
    for (int i = 0; i < 82; i++)
        w[i] = l[2];
    w[0] = 0x300;
    w[1] = l[0];
    w[2] = w[14] = w[46] = w[48] = w[80] = 0;
    w[3] = l[1];
    w[15] = w[49] = l[3];
    w[47] = l[4];
    w[81] = l[5];
    for (int i = 0; i < 82; i++)
        mem_write32(ctx, out + 4 * i, w[i]);
    ctx->r[0] = out + 328;
    ctx->r[1] = 0;
    ctx->r[2] = l[5];
    ctx->r[3] = 0;
    ctx->r[12] = out + 200;
    RETURN_TO(ctx->r[14]);
}

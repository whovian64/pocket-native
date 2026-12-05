/* words: E92D0FF0 E3A0C004 E5902030 E3520000 12021001 11520001 9A000002 E2811002 E1520001 8AFFFFFC
   E5903024 E5906018 E3A02000 E3530000 E1A01002 9A00001B E3E0A00F E3A08008 E3A0B010 E590401C
   E0863101 E08A5201 E08C9201 E7843201 E590401C E0883201 E2817001 E7842003 E590401C E0855004
   E7845009 E5904024 E1540007 9A000003 E590401C E08B5201 E0855004 E7845003 E5903020 E7832101
   E5903024 E2811001 E1530001 8AFFFFE6 E590101C E580202C E5A01028 E5802008 E8BD0FF0 E12FFF1E */
#include "overrides.h"

/* a pool's free list rebuilt (pool): its 16 byte nodes at +28 linked both
   ways over the items at +24, the words at +32 cleared, without the
   original's loop up to the count at +48 that works out a number it then
   drops. it reads the pool's fields again after each store, as the
   original does, and leaves the registers as it does */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t pool = ctx->r[0], count = mem_read32(ctx, pool + 36), items = mem_read32(ctx, pool + 24), i = 0;
    if (count) {
        do {
            uint32_t at = 16 * i;
            mem_write32(ctx, mem_read32(ctx, pool + 28) + at, items + 4 * i);
            mem_write32(ctx, mem_read32(ctx, pool + 28) + at + 8, 0);
            uint32_t nodes = mem_read32(ctx, pool + 28);
            mem_write32(ctx, nodes + at + 4, nodes + at - 16);
            if (mem_read32(ctx, pool + 36) > i + 1) {
                nodes = mem_read32(ctx, pool + 28);
                mem_write32(ctx, nodes + at + 8, nodes + at + 16);
            }
            mem_write32(ctx, mem_read32(ctx, pool + 32) + 4 * i, 0);
            count = mem_read32(ctx, pool + 36);
            i++;
        } while (count > i);
    }
    uint32_t nodes = mem_read32(ctx, pool + 28);
    mem_write32(ctx, pool + 44, 0);
    mem_write32(ctx, pool + 40, nodes);
    mem_write32(ctx, pool + 48, 0);
    ctx->r[0] = pool + 40;
    ctx->r[1] = nodes;
    ctx->r[2] = 0;
    ctx->r[3] = count;
    ctx->r[12] = 4;
    RETURN_TO(ctx->r[14]);
}

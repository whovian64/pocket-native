#include "overrides.h"

/* the runtime's array constructor (array, constructor, size, count), an
   element at a time through a pointer to the constructor, a call through
   the host each. the game makes millions of four-float elements this way,
   three of one value and a fourth, so that constructor is done here and
   any other is called as the original does, as is another version */
RECOMP_OVERRIDE(0x00100051) {
    uint32_t array = ctx->r[0], constructor = ctx->r[1], size = ctx->r[2], count = ctx->r[3];
    /* push {r0-r7, lr}; sub sp, #4, and vldr s0, [pc, #20] ... bx lr */
    if (constructor != 0x00359220 || mem_read32(ctx, 0x00100050) != 0xB081B5FFu || mem_read32(ctx, 0x00359220) != 0xED9F0A05u || mem_read32(ctx, 0x00359238) != 0xE12FFF1Eu) {
        CALL(RECOMP_ORIGINAL(0x00100051));
        return;
    }
    uint32_t value = mem_read32(ctx, 0x0035923C), last = mem_read32(ctx, 0x00359240);
    for (uint32_t at = array, left = count; left; left--, at += size) {
        mem_write32(ctx, at, value);
        mem_write32(ctx, at + 4, value);
        mem_write32(ctx, at + 8, value);
        mem_write32(ctx, at + 12, last);
    }
    if (count) {
        ctx->vfp[0] = value;
        ctx->vfp[1] = last;
        ctx->r[1] = array + (count - 1) * size + 8;
    }
    RETURN_TO(ctx->r[14]);
}

#include "overrides.h"

/* the runtime's __aeabi_vec_ctor_nocookie_nodtor (array, constructor,
   size, count): an array made an element at a time through a pointer to
   its constructor. a world makes arrays of four floats of one value this
   way every frame, each element a call through the host for six
   instructions, so those two constructors are done here and any other
   is called as the original does */
RECOMP_OVERRIDE(0x0010064D) {
    uint32_t array = ctx->r[0], constructor = ctx->r[1], size = ctx->r[2], count = ctx->r[3];
    /* push {r0-r7, lr}; sub sp, #4 and the constructors as decoded, else
       another version of the title, which runs as it is */
    if (mem_read32(ctx, 0x0010064C) != 0xB081B5FFu || mem_read32(ctx, 0x0011BD1C) != 0xE12FFF1Eu || mem_read32(ctx, 0x0011BD20) != 0xED9F0A04u) {
        CALL(RECOMP_ORIGINAL(0x0010064D));
        return;
    }
    if (constructor == 0x0011BD20) {
        /* vldr s0, [pc, #16] and four vstr s0 at r0 */
        uint32_t value = mem_read32(ctx, 0x0011BD38);
        for (uint32_t at = array; count; count--, at += size) {
            mem_write32(ctx, at, value);
            mem_write32(ctx, at + 4, value);
            mem_write32(ctx, at + 8, value);
            mem_write32(ctx, at + 12, value);
        }
        ctx->vfp[0] = value;
    } else if (constructor != 0x0011BD1C) {
        /* bx lr does nothing at all */
        CALL(RECOMP_ORIGINAL(0x0010064D));
        return;
    }
    ctx->r[0] = array;
    RETURN_TO(ctx->r[14]);
}

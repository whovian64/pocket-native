/* words: ECB10A0C E5802004 ED800A04 EDC00A03 ED801A02 EDC01A00 ED802A08 EDC02A07 ED803A06 EDC03A05
   ED804A0C EDC04A0B ED805A0A EDC05A09 E12FFF1E */
#include "overrides.h"

/* the sdk's 3x4 matrix into a gpu uniform write (command, matrix, header):
   the header in the second word and each row reversed around it, as the
   shader reads w first, all read before any is written. it leaves s0-s11
   the matrix as loaded and r1 past it, bits as they are, as vldm and vstr
   move them */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t out = ctx->r[0], in = ctx->r[1];
    static const uint8_t at[12] = {16, 12, 8, 0, 32, 28, 24, 20, 48, 44, 40, 36};
    for (int i = 0; i < 12; i++)
        ctx->vfp[i] = mem_read32(ctx, in + 4 * i);
    mem_write32(ctx, out + 4, ctx->r[2]);
    for (int i = 0; i < 12; i++)
        mem_write32(ctx, out + at[i], ctx->vfp[i]);
    ctx->r[1] = in + 48;
    RETURN_TO(ctx->r[14]);
}

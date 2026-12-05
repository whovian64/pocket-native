/* words: ED2D8B0A ECB28A08 ED91CA00 EDD1CA04 EE2C0A08 EE6C0A28 EE2C1A09 EE6C1A29 ED91CA08 EE2C2A88
   EE6C2AA8 EE2C3A89 EE6C3AA9 EDD1CA0C EE2C4A08 EE6C4A28 EE2C5A09 EE6C5A29 ED91CA01 EE2C6A88
   EE6C6AA8 EE2C7A89 EE6C7AA9 EDD1CA05 ECB28A04 EE0C0A0A EE4C0A2A EE0C1A0B EE4C1A2B ED91CA09
   EE0C2A8A EE4C2AAA EE0C3A8B EE4C3AAB EDD1CA0D EE0C4A0A EE4C4A2A EE0C5A0B EE4C5A2B ED91CA02
   EE0C6A8A EE4C6AAA EE0C7A8B EE4C7AAB EDD1CA06 EC92AA04 EE0C0A08 EE4C0A28 EE0C1A09 EE4C1A29
   ED91CA0A EE0C2A88 EE4C2AA8 EE0C3A89 EE4C3AA9 EDD1CA0E EE0C4A08 EE4C4A28 EE0C5A09 EE4C5A29
   ED91CA03 EE0C6A88 EE4C6AA8 EE0C7A89 EE4C7AA9 EDD1CA07 EE0C0A0A EE4C0A2A EE0C1A0B EE4C1A2B
   ED91CA0B EE0C2A8A EE4C2AAA EE0C3A8B EE4C3AAB EDD1CA0F EE0C4A0A EE4C4A2A EE0C5A0B EE4C5A2B
   EE0C6A8A EE4C6AAA EE0C7A8B EE4C7AAB ECBD8B0A EC800A10 E12FFF1E */
#include "overrides.h"

typedef float vector __attribute__((vector_size(16)));
typedef uint32_t lanes __attribute__((vector_size(16)));

/* results as the guest's vmul or vmla leaves them, as vfp_set_s */
static inline vector result(uint32_t fpscr, vector value) {
#if !RECOMP_HARDWARE_FLOAT
    lanes v = (lanes)value;
    if (fpscr & FPSCR_FZ) {
        lanes tiny = (lanes)((v & 0x7F800000u) == 0);
        v = (tiny & (v & 0x80000000u)) | (~tiny & v);
    }
    if (fpscr & FPSCR_DN) {
        lanes nan = (lanes)((v & 0x7FFFFFFFu) > 0x7F800000u);
        v = (nan & 0x7FC00000u) | (~nan & v);
    }
    value = (vector)v;
#else
    (void)fpscr;
#endif
    return value;
}

static inline float load(Context *ctx, uint32_t address) {
    union { uint32_t u; float f; } v = {mem_read32(ctx, address)};
    return v.f;
}

static inline vector row(Context *ctx, uint32_t address) {
    return (vector){load(ctx, address), load(ctx, address + 4), load(ctx, address + 8), load(ctx, address + 12)};
}

/* the sdk's 4x4 matrix product (out, a, b) in vfp registers: each element
   a vmul and three vmla in the original's order, rounded and flushed as each
   is, a row at a time. it reads all of a and b before it writes, so out may
   be either, and leaves s0-s15 the product and r2 past b's third row. in
   short vector mode its vmul and vmla work on more, as the original does */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t out = ctx->r[0], a = ctx->r[1], b = ctx->r[2], fpscr = *ctx->fpscr;
    if (UNLIKELY(fpscr & FPSCR_LEN)) {
        CALL(RECOMP_ORIGINAL(ADDRESS));
        return;
    }
    vector n[4], m[4];
    for (int i = 0; i < 4; i++) {
        n[i] = row(ctx, b + 16 * i);
        m[i] = row(ctx, a + 16 * i);
    }
    for (int i = 0; i < 4; i++) {
        vector s = result(fpscr, m[i][0] * n[0]);
        s = result(fpscr, s + m[i][1] * n[1]);
        s = result(fpscr, s + m[i][2] * n[2]);
        s = result(fpscr, s + m[i][3] * n[3]);
        lanes bits = (lanes)s;
        for (int j = 0; j < 4; j++) {
            mem_write32(ctx, out + 16 * i + 4 * j, bits[j]);
            ctx->vfp[4 * i + j] = bits[j];
        }
    }
    ctx->r[2] = b + 48;
    RETURN_TO(ctx->r[14]);
}

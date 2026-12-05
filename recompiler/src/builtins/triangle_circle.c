/* words: ED2D8B06 EDD33A00 E59D0018 ED921A00 EDDF0A3C ED934A02 EDD04A00 EE732AC1 ED922A02 EE747AE3
   EE318A64 ED905A02 EE741A42 EDD15A00 EE756A44 EE327A45 ED916A02 EE223AA2 EE678AA7 EE289A08
   EE003AA0 EE408AA0 EE009AA0 EE013AA1 EE468AA6 EE079A07 EEB1AAC3 EEB03A4A EEF19AE8 EEF49AC3
   EEF18AC9 EEF1FA10 DA000004 EEF02A67 EEF01A66 EEB03A69 EEB01A63 EEB02A44 EEF48AC3 EEF1FA10
   DA000004 EEF02A48 EEF01A47 EEB03A68 EEB01A64 EEB02A45 EDDF3A13 EE233A23 EDDF3A12 EE824AA3
   EE311A04 EE300A03 EEC12AA3 EE751AC1 EE322A22 EE611AA1 EE361A42 EE401AA0 EE411A01 EEF10AE1
   EEF40AC0 EEF1FA10 ECBD8B06 33A00001 23A00000 E12FFF1E */
#include "overrides.h"

/* a result as the guest's vfp leaves it, as vfp_set_s */
static inline float result(uint32_t fpscr, float value) {
    union { float f; uint32_t u; } v = {value};
    if (!RECOMP_HARDWARE_FLOAT && (fpscr & FPSCR_FZ) && !(v.u & 0x7F800000u) && (v.u & 0x007FFFFFu)) v.u &= 0x80000000u;
    if (!RECOMP_HARDWARE_FLOAT && (v.u & 0x7FFFFFFFu) > 0x7F800000u && (fpscr & FPSCR_DN)) v.u = 0x7FC00000u;
    return v.f;
}

static inline float load(Context *ctx, uint32_t address) {
    union { uint32_t u; float f; } v = {mem_read32(ctx, address)};
    return v.f;
}

static inline uint32_t bits(float value) {
    union { float f; uint32_t u; } v = {value};
    return v.u;
}

/* whether a circle reaches past a triangle's longest side on the ground
   (unused, point, three corners with the third on the stack, s0 the
   radius), op for op as the original, its constants read from its literal
   pool past its words, rounded and flushed as each is, leaving its
   registers and fpscr flags as it does. in short vector mode its ops on
   the upper registers work on more, so that goes to the original */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t fpscr = *ctx->fpscr, c = mem_read32(ctx, ctx->r[13]);
    if (UNLIKELY(fpscr & FPSCR_LEN)) {
        CALL(RECOMP_ORIGINAL(ADDRESS));
        return;
    }
#define F(x) result(fpscr, (x))
    float s0 = vfp_s(ctx, 0), s1 = load(ctx, ADDRESS + 0x108), s2 = load(ctx, ctx->r[2]), s4 = load(ctx, ctx->r[2] + 8);
    float s7 = load(ctx, ctx->r[3]), s8 = load(ctx, ctx->r[3] + 8), s9 = load(ctx, c), s10 = load(ctx, c + 8);
    float s11 = load(ctx, ctx->r[1]), s12 = load(ctx, ctx->r[1] + 8);
    float s5 = F(s7 - s2), s15 = F(s9 - s7), s16 = F(s2 - s9), s3 = F(s8 - s4), s13 = F(s10 - s8), s14 = F(s4 - s10);
    float s6 = F(s5 * s5), s17 = F(s15 * s15), s18 = F(s16 * s16);
    s6 = F(s6 + s1 * s1);
    s17 = F(s17 + s1 * s1);
    s18 = F(s18 + s1 * s1);
    s6 = F(s6 + s3 * s3);
    s17 = F(s17 + s13 * s13);
    s18 = F(s18 + s14 * s14);
    s6 = F(__builtin_sqrtf(s6));
    float s19 = F(__builtin_sqrtf(s17));
    s17 = F(__builtin_sqrtf(s18));
    if (s19 > s6) {
        s5 = s15;
        s3 = s13;
        s6 = s19;
        s2 = s7;
        s4 = s8;
    }
    if (s17 > s6) {
        s5 = s16;
        s3 = s14;
        s6 = s17;
        s2 = s9;
        s4 = s10;
    }
    s7 = load(ctx, ADDRESS + 0x10C);
    s6 = F(s6 * s7);
    s7 = load(ctx, ADDRESS + 0x110);
    s8 = F(s5 / s7);
    s2 = F(s2 + s8);
    s0 = F(s0 + s6);
    s5 = F(s3 / s7);
    s3 = F(s11 - s2);
    s4 = F(s4 + s5);
    s3 = F(s3 * s3);
    s2 = F(s12 - s4);
    s3 = F(s3 + s1 * s1);
    s3 = F(s3 + s2 * s2);
    s1 = F(__builtin_sqrtf(s3));
#undef F
    vfp_compare(ctx, s1, s0);
    const float regs[16] = {s0, s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14, s15};
    for (int i = 0; i < 16; i++)
        ctx->vfp[i] = bits(regs[i]);
    ctx->r[0] = (double)s1 < (double)s0;
    RETURN_TO(ctx->r[14]);
}

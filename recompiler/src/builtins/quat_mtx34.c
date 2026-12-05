/* words: EC910A02 E3520000 EDD11A02 ED911A03 EE602A00 EDDF3A2B ED9F3A2B EE402AA0 EE412AA1 EE412A01
   EE832AA2 EE602A82 EE603A02 EE212A82 EE604AA2 EE204A23 EE611A82 EE205A82 EE613A23 EE610A22
   EE602A22 EE211A02 EE200A02 EE745AA1 EE346A21 EE744A24 EE354A63 EE753A23 EE721AC1 EE321A81
   EE302A20 EE702A60 EE330A65 EE335A46 EE333A64 0A000003 EDDF0A0E EDC00A03 EDC00A07 EDC00A0B
   ED800A00 ED801A04 ED805A05 ED804A06 EDC02A08 EDC03A09 ED803A0A E2801004 ECC11A02 E12FFF1E */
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

/* the sdk's rotation matrix from a quaternion (out, quaternion, whether to
   zero the translation), op for op as the original, its constants read
   from its literal pool past its words, rounded and flushed as each is,
   leaving its registers as it does. in short vector mode its ops on the
   upper registers work on more, as the original does */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t out = ctx->r[0], q = ctx->r[1], fpscr = *ctx->fpscr;
    if (UNLIKELY(fpscr & FPSCR_LEN)) {
        CALL(RECOMP_ORIGINAL(ADDRESS));
        return;
    }
#define F(x) result(fpscr, (x))
    float s0 = load(ctx, q), s1 = load(ctx, q + 4), s3 = load(ctx, q + 8), s2 = load(ctx, q + 12);
    float s5 = F(s0 * s0), s7 = load(ctx, ADDRESS + 0xC8), s6 = load(ctx, ADDRESS + 0xCC), s4, s8, s9, s10, s11, s12;
    s5 = F(s5 + s1 * s1);
    s5 = F(s5 + s3 * s3);
    s5 = F(s5 + s2 * s2);
    s4 = F(s7 / s5);
    s5 = F(s1 * s4);
    s7 = F(s0 * s4);
    s4 = F(s3 * s4);
    s9 = F(s1 * s5);
    s8 = F(s0 * s7);
    s3 = F(s3 * s4);
    s10 = F(s1 * s4);
    s7 = F(s2 * s7);
    s1 = F(s2 * s5);
    s5 = F(s0 * s5);
    s2 = F(s2 * s4);
    s0 = F(s0 * s4);
    s11 = F(s9 + s3);
    s12 = F(s8 + s3);
    s9 = F(s8 + s9);
    s8 = F(s10 - s7);
    s7 = F(s10 + s7);
    s3 = F(s5 - s2);
    s2 = F(s5 + s2);
    s4 = F(s0 + s1);
    s5 = F(s0 - s1);
    s0 = F(s6 - s11);
    s10 = F(s6 - s12);
    s6 = F(s6 - s9);
#undef F
    uint32_t s1bits = bits(s1);
    if (ctx->r[2]) {
        s1bits = mem_read32(ctx, ADDRESS + 0xD0);
        mem_write32(ctx, out + 12, s1bits);
        mem_write32(ctx, out + 28, s1bits);
        mem_write32(ctx, out + 44, s1bits);
    }
    mem_write32(ctx, out, bits(s0));
    mem_write32(ctx, out + 16, bits(s2));
    mem_write32(ctx, out + 20, bits(s10));
    mem_write32(ctx, out + 24, bits(s8));
    mem_write32(ctx, out + 32, bits(s5));
    mem_write32(ctx, out + 36, bits(s7));
    mem_write32(ctx, out + 40, bits(s6));
    mem_write32(ctx, out + 4, bits(s3));
    mem_write32(ctx, out + 8, bits(s4));
    const float regs[13] = {s0, 0, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12};
    for (int i = 0; i < 13; i++)
        ctx->vfp[i] = bits(regs[i]);
    ctx->vfp[1] = s1bits;
    ctx->r[1] = out + 4;
    RETURN_TO(ctx->r[14]);
}

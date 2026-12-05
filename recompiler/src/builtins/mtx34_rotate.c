/* words: EDDF1A77 E92D03F0 EEB40AE1 E59F21D4 EEF1FA10 EEB00AC0 EEF40AE1 33A03001 23A03000 EE105A10
   EEF1FA10 EEF00AE0 EEB41AE1 33A0C001 23A0C000 EEF1FA10 EEB01AC1 EDDF1A68 33A04001 23A04000
   E1550002 BA000003 EE300A61 EE105A10 E1550002 AAFFFFFB EE105A90 E1550002 BA000003 EE700AE1
   EE105A90 E1550002 AAFFFFFB EE115A10 E1550002 BA000003 EE311A61 EE115A10 E1550002 AAFFFFFB
   EEFC1AC0 E3530000 EE112A90 EEFC1AE0 E6FF2072 E20270FF EE115A90 EEFC1AC1 E6FF5075 E20580FF
   EE116A90 EE012A90 E59F2118 E6FF6076 E20690FF EEB82A61 EE015A90 E0825207 EDD53A01 EEF82A61
   EE016A90 E0826208 EE302A42 E0822209 ED960A00 ED924A01 EEF81A61 EE702AE2 EDD20A00 E2822008
   ECD26A02 E2802024 EE313A61 ED951A00 E2855008 EDD61A01 E2866008 ECD54A02 ECD65A02 EE021A24
   EE430A26 EE423A05 EE020AA5 EE034A07 EE421A86 1EB11A41 E35C0000 1EB10A40 E3540000 1EF10A60
   EE213A04 EE232A84 EE244A21 EEF12A40 E3510000 EE635AA0 EE215A20 EE600AA1 EDC02A08 EE211A21
   EE631AA1 ED804A00 EEF02A65 EEF04A45 EDC00A04 EE532A00 EE153A80 EE424A00 EE052A00 EDC02A01
   ED803A06 EDC04A02 ED802A05 EC821A02 0A000003 E3A01000 E580100C E580101C E580102C E8BD03F0
   E12FFF1E */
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

static inline float absolute(float value) {
    union { uint32_t u; float f; } v = {bits(value) & 0x7FFFFFFFu};
    return v.f;
}

/* the sdk's rotation matrix from x, y and z angles in table units (out,
   whether to zero the translation, s0-s2), op for op as the original: the
   angles' sizes brought under its limit by repeated vsub, sine and cosine
   from its table with a vmla each over the fraction, its constants read
   from its literal pool past its words, rounded and flushed as each is,
   leaving its registers and fpscr flags as it does. angles of 2^24 and
   up, infinite or nan, which take its loops long or forever, and short
   vector mode go to the original */
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t out = ctx->r[0], fpscr = *ctx->fpscr;
    float s0 = vfp_s(ctx, 0), s1 = vfp_s(ctx, 1), s2 = vfp_s(ctx, 2);
    if (UNLIKELY(fpscr & FPSCR_LEN) || (bits(absolute(s0)) >= 0x4B800000u) | (bits(absolute(s1)) >= 0x4B800000u) |
        (bits(absolute(s2)) >= 0x4B800000u)) {
        CALL(RECOMP_ORIGINAL(ADDRESS));
        return;
    }
#define F(x) result(fpscr, (x))
    float zero = load(ctx, ADDRESS + 0x1E4), step = load(ctx, ADDRESS + 0x1EC);
    int32_t limit = (int32_t)mem_read32(ctx, ADDRESS + 0x1E8);
    uint32_t table = mem_read32(ctx, ADDRESS + 0x1F0);
    uint32_t x = (double)s0 < (double)zero, y = (double)s1 < (double)zero, z = (double)s2 < (double)zero;
    vfp_compare(ctx, s2, zero);
    s0 = absolute(s0);
    s1 = absolute(s1);
    s2 = absolute(s2);
    while ((int32_t)bits(s0) >= limit)
        s0 = F(s0 - step);
    while ((int32_t)bits(s1) >= limit)
        s1 = F(s1 - step);
    while ((int32_t)bits(s2) >= limit)
        s2 = F(s2 - step);
    uint32_t r2 = vfp_to_u32(s0) & 0xFFFF, r5 = vfp_to_u32(s1) & 0xFFFF, r6 = vfp_to_u32(s2) & 0xFFFF;
    uint32_t tx = table + (r2 & 0xFF) * 16, ty = table + (r5 & 0xFF) * 16, tz = table + (r6 & 0xFF) * 16;
    float s4 = F(s0 - F((float)r2)), s5 = F(s1 - F((float)r5)), s6 = F(s2 - F((float)r6));
    float s3, s7, s8, s9, s10, s11, s12, s13, s14;
    s2 = load(ctx, tx), s7 = load(ctx, tx + 4), s9 = load(ctx, tx + 8), s10 = load(ctx, tx + 12);
    s0 = load(ctx, ty), s3 = load(ctx, ty + 4), s11 = load(ctx, ty + 8), s12 = load(ctx, ty + 12);
    s1 = load(ctx, tz), s8 = load(ctx, tz + 4), s13 = load(ctx, tz + 8), s14 = load(ctx, tz + 12);
    s2 = F(s2 + s4 * s9);
    s1 = F(s1 + s6 * s13);
    s7 = F(s7 + s4 * s10);
    s0 = F(s0 + s5 * s11);
    s8 = F(s8 + s6 * s14);
    s3 = F(s3 + s5 * s12);
    if (x)
        s2 = -s2;
    if (y)
        s0 = -s0;
    if (z)
        s1 = -s1;
    s6 = F(s2 * s8);
    s4 = F(s7 * s8);
    s8 = F(s8 * s3);
    s5 = -s0;
    s11 = F(s7 * s1);
    s10 = F(s2 * s1);
    s1 = F(s1 * s3);
    mem_write32(ctx, out + 32, bits(s5));
    s2 = F(s2 * s3);
    s3 = F(s7 * s3);
    mem_write32(ctx, out, bits(s8));
    s5 = s11;
    s9 = s10;
    mem_write32(ctx, out + 16, bits(s1));
    s5 = F(-s5 + s6 * s0);
    s6 = F(-s6 + s11 * s0);
    s9 = F(s9 + s4 * s0);
    s4 = F(s4 + s10 * s0);
#undef F
    mem_write32(ctx, out + 4, bits(s5));
    mem_write32(ctx, out + 24, bits(s6));
    mem_write32(ctx, out + 8, bits(s9));
    mem_write32(ctx, out + 20, bits(s4));
    mem_write32(ctx, out + 36, bits(s2));
    mem_write32(ctx, out + 40, bits(s3));
    if (ctx->r[1]) {
        mem_write32(ctx, out + 12, 0);
        mem_write32(ctx, out + 28, 0);
        mem_write32(ctx, out + 44, 0);
    }
    const float regs[15] = {s0, s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14};
    for (int i = 0; i < 15; i++)
        ctx->vfp[i] = bits(regs[i]);
    ctx->r[1] = 0;
    ctx->r[2] = out + 36;
    ctx->r[3] = x;
    ctx->r[12] = y;
    RETURN_TO(ctx->r[14]);
}

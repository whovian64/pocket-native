/* halves: B5FF B081 001C 000E 0017 2900 D006 9D01 E002 0028 47B0 19ED 1E64 D2FA 9801 B005 BDF0 */
#include "overrides.h"

/* the runtime's __aeabi_vec_ctor_nocookie_nodtor (array, constructor, size,
   count): an array made an element at a time through a pointer to its
   constructor, a call through the host each. games make millions of vectors
   of four floats this way, so the constructors that do nothing, set all four
   to one value or three to one and the last to another are done here, known
   by their code, and any other is called as the original does. with as many
   instructions as the original, whose older form tests the count before it
   starts and not the constructor */
RECOMP_OVERRIDE(ADDRESS) {
    static const uint32_t same[6] = {0xED9F0A04u, 0xED800A00u, 0xED800A01u, 0xED800A02u, 0xED800A03u, 0xE12FFF1Eu};
    static const uint32_t apart[7] = {0xED9F0A05u, 0xEDDF0A05u, 0xED800A00u, 0xED800A01u, 0xE2801008u, 0xEC810A02u, 0xE12FFF1Eu};
    uint32_t array = ctx->r[0], constructor = ctx->r[1], size = ctx->r[2], count = ctx->r[3];
    uint32_t first = !constructor ? 0 : !(constructor & 3) ? mem_read32(ctx, constructor)
                   : constructor & 1 && mem_read16(ctx, constructor & ~1u) == 0x4770 ? 0xE12FFF1Eu : 0;
    uint32_t cost = first == 0xE12FFF1Eu ? 1 : first == same[0] ? 6 : first == apart[0] ? 7 : 0;
    const uint32_t *code = cost == 6 ? same : apart;
    for (uint32_t i = 1; cost > 1 && i < cost; i++)
        if (mem_read32(ctx, constructor + 4 * i) != code[i])
            cost = 0;
    if (!cost || !count) {
        CALL(RECOMP_ORIGINAL(ADDRESS));
        return;
    }
    if (cost > 1) {
        uint32_t value = mem_read32(ctx, constructor + (cost == 6 ? 0x18 : 0x1C));
        uint32_t last = cost == 6 ? value : mem_read32(ctx, constructor + 0x20);
        for (uint32_t at = array, left = count; left; left--, at += size) {
            mem_write32(ctx, at, value);
            mem_write32(ctx, at + 4, value);
            mem_write32(ctx, at + 8, value);
            mem_write32(ctx, at + 12, last);
        }
        ctx->vfp[0] = value;
        if (cost == 7) {
            ctx->vfp[1] = last;
            ctx->r[1] = array + (count - 1) * size + 8;
        }
    }
    ctx->budget -= 14 + count * (mem_read16(ctx, (ADDRESS & ~1u) + 10) == 0x2900 ? 5 : 6) + count * cost;
    RETURN_TO(ctx->r[14]);
}

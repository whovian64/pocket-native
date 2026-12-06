/* words: E92D0013 E28D2004 E890000A E1A0C121 E35C0000 E3A01000 9A000004 E59D4004 E7834101 E2811001
   E15C0001 8AFFFFFA E5900000 E0831101 E2000003 E3500001 05D20000 05C10000 0A000009 E3500002
   0A000003 E3500003 05D20002 05C10002 1A000003 E5D20001 E5C10001 E5D20000 E5C10000 E28DD008
   E49D4004 E12FFF1E */
#include "overrides.h"

/* a fill (span, value): the span's size at +0 and address at +4, its words
   set to the value, the bytes past the last whole word to the value's first
   bytes. the size is read again after the words, as the original does, and
   the registers left as it leaves them, the words it pushes aside */
#ifdef __clang__
__attribute__((no_builtin("memset")))
#else
__attribute__((optimize("no-tree-loop-distribute-patterns")))
#endif
RECOMP_OVERRIDE(ADDRESS) {
    uint32_t span = ctx->r[0], value = ctx->r[1], words = mem_read32(ctx, span) >> 2, dst = mem_read32(ctx, span + 4);
#ifdef RECOMP_FASTMEM
    uint8_t *at = RECOMP_VIEW(ctx) + dst;
    for (uint32_t i = 0; i < words; i++)
        __builtin_memcpy(at + 4 * i, &value, 4);
#else
    for (uint32_t i = 0; i < words; i++)
        mem_write32(ctx, dst + 4 * i, value);
#endif
    uint32_t end = dst + 4 * words, rest = mem_read32(ctx, span) & 3;
    for (uint32_t i = 0; i < rest; i++)
        mem_write8(ctx, end + i, value >> 8 * i);
    ctx->r[0] = rest ? value & 0xFF : 0;
    ctx->r[1] = end;
    ctx->r[2] = ctx->r[13] - 8;
    ctx->r[3] = dst;
    ctx->r[12] = words;
    RETURN_TO(ctx->r[14]);
}
